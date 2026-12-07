//! Native bridge to the official Codex CLI's local account and one-turn chat.
#![forbid(unsafe_code)]

use athena_core::{EngineError, ModelDelta, ModelRequest, Provider, Role, TurnEnd, Usage};
use athena_providers::{
    antigravity::{detect_antigravity_environment, AntigravityEnvironment, AntigravityRuntimeMode},
    CompatibleCapabilities, ModelCapabilities, ProviderCapabilities,
};
use serde::Serialize;
use std::{
    env, fs,
    future::Future,
    io::{self, Read},
    path::PathBuf,
    pin::Pin,
    process::{ExitStatus, Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::RwLock,
    time::timeout,
};

pub(super) const PROVIDER_ID: &str = "chatgpt_oauth";
const MODELS: &[&str] = &[
    "gpt-6-luna",
    "gpt-6.2-astra",
    "gpt-5.4",
    "gpt-5.3-codex",
    "o3",
    "o4-mini",
];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh"];
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const TURN_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REPLY_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EVENTS_BYTES: u64 = 8 * 1024 * 1024;
const CHATGPT_ONLY: &str = r#"forced_login_method="chatgpt""#;
const API_KEY_ONLY: &str = r#"forced_login_method="api""#;
const FILE_STORE: &str = r#"cli_auth_credentials_store="file""#;
const KEYRING_STORE: &str = r#"cli_auth_credentials_store="keyring""#;
const CODEX_MISSING: &str = "Install the Codex CLI to connect a ChatGPT account.";
static ACCOUNT: RwLock<()> = RwLock::const_new(());
static CHATGPT_READY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AccountMode {
    None,
    Chatgpt,
    ApiKey,
}

#[derive(Debug, Serialize)]
pub(crate) struct ChatGptOAuthStatus {
    installed: bool,
    version: Option<String>,
    logged_in: bool,
    account_mode: AccountMode,
    models: &'static [&'static str],
    default_model: Option<&'static str>,
    reasoning_efforts: &'static [&'static str],
    #[serde(skip)]
    study_model: Result<Option<&'static str>, String>,
}

impl ChatGptOAuthStatus {
    fn new(installed: bool, version: Option<String>, account_mode: AccountMode) -> Self {
        let logged_in = account_mode != AccountMode::None;
        Self {
            installed,
            version,
            logged_in,
            account_mode,
            models: if logged_in { MODELS } else { &[] },
            default_model: logged_in.then_some(MODELS[0]),
            reasoning_efforts: if logged_in { EFFORTS } else { &[] },
            study_model: Ok(None),
        }
    }

    pub(super) fn chatgpt_model(&self) -> Option<&'static str> {
        self.study_model.as_ref().ok().copied().flatten()
    }
}

#[derive(Default)]
pub(super) struct ChatGptCodexProvider {
    #[cfg(test)]
    cli: Option<CodexCli>,
}

impl ChatGptCodexProvider {
    pub(super) async fn models(&self) -> Result<Vec<String>, EngineError> {
        let _account = ACCOUNT.read().await;
        self.signed_in_cli()
            .await?
            .credential_store(AccountMode::Chatgpt)
            .await
            .map_err(|error| EngineError::new("invalid_credentials", error))?;
        Ok(MODELS.iter().map(|model| (*model).to_owned()).collect())
    }

    pub(super) fn negotiated_capabilities(
        &self,
        model: &str,
    ) -> Result<ProviderCapabilities, EngineError> {
        validate_model(model)?;
        Ok(ProviderCapabilities::Compatible(CompatibleCapabilities {
            model_capabilities_verified: false,
            adapter: ModelCapabilities {
                model: model.to_owned(),
                streaming: true,
                tools: false,
                system_messages: true,
                multi_turn: true,
                token_usage: true,
                structured_output: false,
                image_input: false,
                reasoning_effort: false,
                reasoning_efforts: vec![],
                cost_tracking: false,
                model_context_window: None,
            },
        }))
    }

    async fn signed_in_cli(&self) -> Result<CodexCli, EngineError> {
        #[cfg(test)]
        let cli = self.cli.clone().or_else(CodexCli::discover);
        #[cfg(not(test))]
        let cli = CodexCli::discover();
        let cli = cli.ok_or_else(|| EngineError::new("provider_unavailable", CODEX_MISSING))?;
        let status = cli
            .status()
            .await
            .map_err(|error| EngineError::new("provider_unavailable", error))?;
        if status.account_mode != AccountMode::Chatgpt {
            return Err(EngineError::new(
                "invalid_credentials",
                "Sign in to the Codex CLI with a ChatGPT account to run this study.",
            ));
        }
        Ok(cli)
    }
}

impl Provider for ChatGptCodexProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn stream<'a, 'b, 'c, 'async_trait>(
        &'a self,
        request: &'b ModelRequest,
        emit: &'c mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Pin<Box<dyn Future<Output = Result<TurnEnd, EngineError>> + Send + 'async_trait>>
    where
        'a: 'async_trait,
        'b: 'async_trait,
        'c: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            validate_model(&request.model)?;
            if !request.tools.is_empty()
                || request.messages.iter().any(|message| {
                    message.role == Role::Tool
                        || !message.tool_calls.is_empty()
                        || message.tool_name.is_some()
                        || message.tool_call_id.is_some()
                })
            {
                return Err(EngineError::new(
                    "unsupported_capability",
                    "ChatGPT study turns only accept text messages.",
                ));
            }
            if !request
                .messages
                .iter()
                .any(|message| !message.content.trim().is_empty())
            {
                return Err(EngineError::new(
                    "invalid_request",
                    "Enter a prompt to start a ChatGPT study turn.",
                ));
            }
            let conversation = serde_json::to_string(&request.messages).map_err(|_| {
                EngineError::new("invalid_request", "Could not encode the conversation.")
            })?;
            let prompt = format!(
                "Continue this conversation. Respect the message roles and produce only the next assistant response.\n\n{conversation}"
            );
            let _account = ACCOUNT.read().await;
            let cli = self.signed_in_cli().await?;
            let (reply, events) = cli
                .exec_turn(
                    AccountMode::Chatgpt,
                    prompt,
                    Some(request.model.clone()),
                    Some("medium".to_owned()),
                    true,
                )
                .await
                .map_err(|error| EngineError::new("provider_error", error))?;
            let usage = verified_usage(&events)?;
            emit(ModelDelta::Text(reply.reply))?;
            Ok(TurnEnd {
                tool_calls: Vec::new(),
                usage,
            })
        })
    }
}

fn validate_model(model: &str) -> Result<(), EngineError> {
    if !MODELS.contains(&model) {
        return Err(EngineError::new(
            "model_not_found",
            "Select a model from the ChatGPT account catalog.",
        ));
    }
    Ok(())
}

fn verified_usage(events: &[u8]) -> Result<Usage, EngineError> {
    let missing_usage = || {
        EngineError::new(
            "usage_unavailable",
            "Codex CLI did not report complete token usage for one finished turn.",
        )
    };
    let mut usage = None;
    for line in events.split(|byte| *byte == b'\n') {
        let Ok(event) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        match event["type"].as_str() {
            Some("turn.completed") => {
                if usage.is_some() {
                    return Err(missing_usage());
                }
                let tokens = |name: &str| {
                    event["usage"][name]
                        .as_u64()
                        .filter(|count| *count > 0)
                        .ok_or_else(missing_usage)
                };
                usage = Some(Usage {
                    input_tokens: Some(tokens("input_tokens")?),
                    output_tokens: Some(tokens("output_tokens")?),
                });
            }
            Some("turn.failed" | "error") => {
                return Err(EngineError::new(
                    "provider_error",
                    "Codex CLI did not finish the turn.",
                ));
            }
            Some("item.completed")
                if event["item"]["type"].as_str() == Some("error")
                    && event["item"]["message"]
                        .as_str()
                        .is_some_and(|message| message.starts_with("model rerouted:")) =>
            {
                return Err(EngineError::new(
                    "model_not_found",
                    "Codex CLI rerouted the requested model during the study turn.",
                ));
            }
            _ => {}
        }
    }
    usage.ok_or_else(missing_usage)
}

#[derive(Debug, Serialize)]
pub(crate) struct ChatGptTurnReply {
    reply: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
    exit_code: i32,
}

#[derive(Debug, Serialize)]
pub(crate) struct AntigravityEnvView {
    agy_cli_found: bool,
    python_sdk_found: bool,
    gemini_api_key_set: bool,
    recommended_mode: Option<AntigravityRuntimeMode>,
    summary: &'static str,
}

impl From<AntigravityEnvironment> for AntigravityEnvView {
    fn from(environment: AntigravityEnvironment) -> Self {
        let detected = environment.summary();
        let (recommended_mode, summary) = match (
            detected.agy_installed,
            detected.python_sdk_installed,
            detected.gemini_api_key_configured,
        ) {
            (true, _, _) => (
                Some(AntigravityRuntimeMode::CliAgy),
                "Antigravity CLI is installed. It manages sign-in and model access.",
            ),
            (false, true, _) => (
                Some(AntigravityRuntimeMode::PythonSdk),
                "Antigravity Python SDK is installed. It requires a separately configured model backend.",
            ),
            (false, false, true) => (
                Some(AntigravityRuntimeMode::GeminiApiKey),
                "GEMINI_API_KEY is configured for direct Gemini access.",
            ),
            (false, false, false) => (
                None,
                "Antigravity CLI, Python SDK, and Gemini API key were not detected.",
            ),
        };
        Self {
            agy_cli_found: detected.agy_installed,
            python_sdk_found: detected.python_sdk_installed,
            gemini_api_key_set: detected.gemini_api_key_configured,
            recommended_mode,
            summary,
        }
    }
}

#[cfg_attr(test, derive(Clone))]
struct CodexCli {
    executable: PathBuf,
    npm_entrypoint: Option<PathBuf>,
    path: Vec<PathBuf>,
}

#[cfg(any(windows, test))]
fn windows_npm_entrypoint(path: &[PathBuf]) -> Option<(PathBuf, PathBuf)> {
    let entrypoint = path.iter().find_map(|dir| {
        let script = dir.join("node_modules/@openai/codex/bin/codex.js");
        (dir.join("codex.cmd").is_file() && script.is_file()).then_some(script)
    })?;
    let node = path
        .iter()
        .map(|dir| dir.join("node.exe"))
        .find(|file| file.is_file())?;
    Some((node, entrypoint))
}

impl CodexCli {
    fn discover() -> Option<Self> {
        let path = env::var_os("PATH").unwrap_or_default();
        let path = env::split_paths(&path).filter(|dir| dir.is_absolute());
        #[cfg(target_os = "macos")]
        let path = path.chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        #[cfg(unix)]
        let path = path.chain(
            env::home_dir()
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(".local/bin")),
        );
        #[cfg(windows)]
        let path = path.chain(
            [("APPDATA", "npm"), ("ProgramFiles", "nodejs")]
                .into_iter()
                .filter_map(|(name, folder)| {
                    let dir = PathBuf::from(env::var_os(name)?);
                    dir.is_absolute().then(|| dir.join(folder))
                }),
        );
        let path: Vec<_> = path.collect();
        let name = format!("codex{}", env::consts::EXE_SUFFIX);
        let executable = path.iter().map(|dir| dir.join(&name)).find(|file| {
            fs::metadata(file).is_ok_and(|metadata| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                }
                #[cfg(not(unix))]
                metadata.is_file()
            })
        });
        let (executable, npm_entrypoint) = match executable {
            Some(executable) => (executable, None),
            #[cfg(windows)]
            None => {
                let (node, entrypoint) = windows_npm_entrypoint(&path)?;
                (node, Some(entrypoint))
            }
            #[cfg(not(windows))]
            None => return None,
        };
        Some(Self {
            executable,
            npm_entrypoint,
            path,
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        if let Some(entrypoint) = &self.npm_entrypoint {
            command.arg(entrypoint);
        }
        command.env_clear();
        if let Ok(path) = env::join_paths(&self.path) {
            command.env("PATH", path);
        }
        // Preserve the local CLI account and browser/platform prerequisites without inheriting API keys or route overrides.
        for name in [
            "HOME",
            "CODEX_HOME",
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
            "SYSTEMROOT",
            "WINDIR",
            "COMSPEC",
            "TMP",
            "TEMP",
            "TMPDIR",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
        ] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .current_dir(env::temp_dir())
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    async fn check(&self, args: &[&str]) -> io::Result<Output> {
        timeout(
            CHECK_TIMEOUT,
            self.command()
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output(),
        )
        .await
        .map_err(io::Error::from)?
    }

    async fn status(&self) -> Result<ChatGptOAuthStatus, String> {
        let output = match self.check(&["--version"]).await {
            Ok(output) if output.status.success() => output,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ChatGptOAuthStatus::new(false, None, AccountMode::None));
            }
            _ => return Err("Could not check the Codex CLI version.".into()),
        };
        let version = [output.stdout, output.stderr].iter().find_map(|stream| {
            String::from_utf8_lossy(stream).lines().find_map(|line| {
                let version = line.trim().strip_prefix("codex-cli ")?;
                valid_option(version).then(|| version.to_owned())
            })
        });
        let output = self
            .check(&["login", "status"])
            .await
            .map_err(|_| "Could not check Codex CLI sign-in status.".to_owned())?;
        let mode = parse_account_mode(&output.stdout, &output.stderr);
        if !output.status.success() && mode != Some(AccountMode::None) {
            return Err("Could not check Codex CLI sign-in status.".into());
        }
        Ok(ChatGptOAuthStatus::new(
            true,
            version,
            mode.unwrap_or(AccountMode::None),
        ))
    }

    async fn store_matches(&self, store: &str, expected: AccountMode) -> Result<bool, String> {
        let failed = "Could not check Codex CLI credential storage.";
        let output = self
            .check(&["-c", store, "login", "status"])
            .await
            .map_err(|_| failed.to_owned())?;
        let mode = parse_account_mode(&output.stdout, &output.stderr);
        if output.status.success() && mode.is_some() {
            return Ok(mode == Some(expected));
        }
        if mode == Some(AccountMode::None) {
            return Ok(false);
        }
        if store == KEYRING_STORE {
            let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
            if stderr.contains("failed to load cli auth from keyring")
                || stderr.contains("failed to load auth from keyring")
                || stderr.contains("keyring unavailable")
                || stderr.contains("keyring is unavailable")
            {
                return Ok(false);
            }
        }
        Err(failed.into())
    }

    async fn credential_store(&self, mode: AccountMode) -> Result<&'static str, String> {
        let (file, keyring) = tokio::try_join!(
            self.store_matches(FILE_STORE, mode),
            self.store_matches(KEYRING_STORE, mode),
        )?;
        match (file, keyring) {
            (true, false) => Ok(FILE_STORE),
            (false, true) => Ok(KEYRING_STORE),
            (true, true) => Err("Codex CLI found matching sign-ins in both credential stores. Resolve the duplicate sign-ins before chatting.".into()),
            (false, false) => Err("Neither Codex CLI credential store matches the configured sign-in.".into()),
        }
    }

    async fn authenticate(&self, login: bool) -> Result<ChatGptOAuthStatus, String> {
        let mut command = self.command();
        let operation = if login { "sign-in" } else { "sign-out" };
        let limit = if login {
            command.args(["-c", CHATGPT_ONLY, "login"]);
            LOGIN_TIMEOUT
        } else {
            command.arg("logout");
            CHECK_TIMEOUT
        };
        let (exit_status, _) =
            run(command, None, limit)
                .await
                .map_err(|error| match error.kind() {
                    io::ErrorKind::NotFound => CODEX_MISSING.to_owned(),
                    io::ErrorKind::TimedOut => format!("Codex CLI {operation} timed out."),
                    _ => format!("Could not finish Codex CLI {operation}."),
                })?;
        let status = self.status().await?;
        let expected = if login {
            AccountMode::Chatgpt
        } else {
            AccountMode::None
        };
        if !exit_status.success() || status.account_mode != expected {
            return Err(format!("Codex CLI {operation} did not complete."));
        }
        Ok(status)
    }

    async fn turn(
        &self,
        mode: AccountMode,
        prompt: String,
        model: Option<String>,
        reasoning_effort: Option<String>,
    ) -> Result<ChatGptTurnReply, String> {
        self.exec_turn(mode, prompt, model, reasoning_effort, false)
            .await
            .map(|(reply, _)| reply)
    }

    async fn exec_turn(
        &self,
        mode: AccountMode,
        prompt: String,
        model: Option<String>,
        reasoning_effort: Option<String>,
        collect_events: bool,
    ) -> Result<(ChatGptTurnReply, Vec<u8>), String> {
        let login_method = match mode {
            AccountMode::Chatgpt => CHATGPT_ONLY,
            AccountMode::ApiKey => API_KEY_ONLY,
            AccountMode::None => return Err("Sign in to the Codex CLI first.".into()),
        };
        let store = self.credential_store(mode).await?;
        let work = tempfile::tempdir().map_err(|_| "Could not create a Codex chat directory.")?;
        let reply_path = work.path().join("reply");
        let mut command = self.command();
        command
            .current_dir(work.path())
            .args([
                "--no-daemon",
                "-c",
                "approval_policy=\"never\"",
                "-c",
                login_method,
                "-c",
                store,
                "-c",
                "model_provider=\"openai\"",
                "-c",
                "mcp_servers={}",
                "-c",
                "web_search=\"disabled\"",
                "-c",
                "project_doc_max_bytes=0",
                "exec",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "--ephemeral",
                "--ignore-user-config",
                "--ignore-rules",
                "--disable",
                "shell_tool",
                "--disable",
                "unified_exec",
                "--disable",
                "multi_agent",
                "--disable",
                "plugins",
                "--disable",
                "apps",
                "--disable",
                "hooks",
                "--disable",
                "browser_use",
                "--disable",
                "computer_use",
                "--enable",
                "skip_host_skill_discovery",
                "--output-last-message",
            ])
            .arg(&reply_path);
        if collect_events {
            command.arg("--json").stdout(Stdio::piped());
        }
        if let Some(model) = &model {
            command.arg(format!("--model={model}"));
        }
        if let Some(effort) = &reasoning_effort {
            command.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
        }
        command.arg("-");
        let (status, events) =
            run(command, Some(&prompt), TURN_TIMEOUT)
                .await
                .map_err(|error| match error.kind() {
                    io::ErrorKind::TimedOut => "Codex CLI chat timed out.",
                    io::ErrorKind::InvalidData => "Codex CLI event output exceeded its size limit.",
                    _ => "Could not run Codex CLI chat.",
                })?;
        if !status.success() {
            return Err("Codex CLI chat failed. Check sign-in and model availability.".into());
        }
        let mut reply = String::new();
        fs::File::open(reply_path)
            .and_then(|file| file.take(MAX_REPLY_BYTES + 1).read_to_string(&mut reply))
            .map_err(|_| "Codex CLI did not produce a readable reply.")?;
        if reply.len() as u64 > MAX_REPLY_BYTES || reply.trim().is_empty() {
            return Err("Codex CLI returned an empty or oversized reply.".into());
        }
        Ok((
            ChatGptTurnReply {
                reply,
                model,
                reasoning_effort,
                exit_code: status.code().unwrap_or_default(),
            },
            events,
        ))
    }
}

async fn run(
    mut command: Command,
    prompt: Option<&str>,
    limit: Duration,
) -> io::Result<(ExitStatus, Vec<u8>)> {
    #[cfg(unix)]
    command.process_group(0);
    if prompt.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let mut group = CodexProcessGroup(child.id());
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let result = timeout(limit, async {
        let write_prompt = async {
            if let Some(prompt) = prompt {
                let mut stdin = stdin.expect("stdin was configured as a pipe");
                stdin.write_all(prompt.as_bytes()).await?;
            }
            io::Result::Ok(())
        };
        let read_events = async {
            let mut events = Vec::new();
            if let Some(stdout) = stdout {
                stdout
                    .take(MAX_EVENTS_BYTES + 1)
                    .read_to_end(&mut events)
                    .await?;
                if events.len() as u64 > MAX_EVENTS_BYTES {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
            Ok(events)
        };
        let (_, events) = tokio::try_join!(write_prompt, read_events)?;
        Ok((child.wait().await?, events))
    })
    .await
    .map_err(io::Error::from)
    .and_then(|result| result);
    #[cfg(unix)]
    if result.is_ok() {
        group.0 = None;
    }
    result
}

#[cfg(unix)]
struct CodexProcessGroup(Option<u32>);

#[cfg(unix)]
impl Drop for CodexProcessGroup {
    fn drop(&mut self) {
        // Cancelling a study must also stop the native CLI under an npm launcher.
        if let Some(pid) = self.0 {
            let _ = std::process::Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .env_clear()
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn parse_account_mode(stdout: &[u8], stderr: &[u8]) -> Option<AccountMode> {
    let stdout = String::from_utf8_lossy(stdout).to_ascii_lowercase();
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let contains = |phrase: &str| stdout.contains(phrase) || stderr.contains(phrase);
    if contains("not logged in") {
        Some(AccountMode::None)
    } else if contains("logged in using an api key") || contains("api key configured") {
        Some(AccountMode::ApiKey)
    } else if contains("logged in") && contains("chatgpt") {
        Some(AccountMode::Chatgpt)
    } else if contains("logged in") {
        Some(AccountMode::ApiKey)
    } else {
        None
    }
}

fn valid_option(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

pub(super) async fn current_status() -> Result<ChatGptOAuthStatus, String> {
    let _account = ACCOUNT.read().await;
    let cli = CodexCli::discover();
    let status = match &cli {
        Some(cli) => cli.status().await,
        None => Ok(ChatGptOAuthStatus::new(false, None, AccountMode::None)),
    };
    remember_status(cli.as_ref(), status).await
}

pub(super) async fn current_model() -> Result<Option<&'static str>, String> {
    current_status().await?.study_model
}

pub(super) fn last_known_chatgpt_ready() -> bool {
    CHATGPT_READY.load(Ordering::Relaxed)
}

async fn remember_status(
    cli: Option<&CodexCli>,
    mut status: Result<ChatGptOAuthStatus, String>,
) -> Result<ChatGptOAuthStatus, String> {
    if let (Some(cli), Ok(status)) = (cli, &mut status) {
        if status.account_mode == AccountMode::Chatgpt {
            status.study_model = cli
                .credential_store(AccountMode::Chatgpt)
                .await
                .map(|_| status.default_model);
        }
    }
    let ready = status
        .as_ref()
        .is_ok_and(|status| status.chatgpt_model().is_some());
    CHATGPT_READY.store(ready, Ordering::Relaxed);
    status
}

async fn update_sign_in(login: bool) -> Result<ChatGptOAuthStatus, String> {
    let _account = ACCOUNT.write().await;
    CHATGPT_READY.store(false, Ordering::Relaxed);
    let cli = CodexCli::discover().ok_or(CODEX_MISSING)?;
    let status = cli.authenticate(login).await;
    remember_status(Some(&cli), status).await
}

#[tauri::command]
pub(crate) async fn chatgpt_oauth_status(
    app: tauri::AppHandle,
) -> Result<ChatGptOAuthStatus, String> {
    let status = current_status().await;
    publish_study_readiness(&app);
    status
}

#[tauri::command]
pub(crate) async fn chatgpt_oauth_login(
    app: tauri::AppHandle,
) -> Result<ChatGptOAuthStatus, String> {
    let status = update_sign_in(true).await;
    publish_study_readiness(&app);
    status
}

#[tauri::command]
pub(crate) async fn chatgpt_oauth_logout(
    app: tauri::AppHandle,
) -> Result<ChatGptOAuthStatus, String> {
    let status = update_sign_in(false).await;
    publish_study_readiness(&app);
    status
}

fn publish_study_readiness(app: &tauri::AppHandle) {
    use tauri::Emitter;
    let _ = app.emit_to(
        tauri::EventTarget::webview_window(super::WINDOW),
        "athena-native-study-account",
        last_known_chatgpt_ready(),
    );
}

#[tauri::command]
pub(crate) async fn chatgpt_oauth_chat_turn(
    prompt: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
) -> Result<ChatGptTurnReply, String> {
    if prompt.trim().is_empty() {
        return Err("Enter a prompt to start ChatGPT chat.".into());
    }
    if model.as_deref().is_some_and(|value| !valid_option(value))
        || reasoning_effort
            .as_deref()
            .is_some_and(|value| !valid_option(value))
    {
        return Err(
            "Model and reasoning effort may only use letters, digits, '.', '_' and '-'.".into(),
        );
    }
    let _account = ACCOUNT.read().await;
    let cli = CodexCli::discover().ok_or(CODEX_MISSING)?;
    let mode = cli.status().await?.account_mode;
    cli.turn(mode, prompt, model, reasoning_effort).await
}

#[tauri::command]
pub(crate) async fn antigravity_environment_status() -> Result<AntigravityEnvView, String> {
    Ok(detect_antigravity_environment().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_status_streams_without_returning_credentials() {
        assert_eq!(
            parse_account_mode(b"", b"WARNING: example\n Logged In Using CHATGPT\n"),
            Some(AccountMode::Chatgpt)
        );
        assert_eq!(
            parse_account_mode(b"Logged in using an API key - ignored", b""),
            Some(AccountMode::ApiKey)
        );
        assert_eq!(
            parse_account_mode(
                b"Logged in using an API key - ignored",
                b"Warning: Try signing in with a ChatGPT account",
            ),
            Some(AccountMode::ApiKey)
        );
        assert_eq!(
            parse_account_mode(b"", b"API key configured - ignored"),
            Some(AccountMode::ApiKey)
        );
        assert_eq!(
            parse_account_mode(b"Status: LOGGED IN", b"Account: ChatGPT"),
            Some(AccountMode::Chatgpt)
        );
        assert_eq!(
            parse_account_mode(b"Status: LOGGED IN", b""),
            Some(AccountMode::ApiKey)
        );
        assert_eq!(
            parse_account_mode(b"Logged in using ChatGPT", b"Status: NoT LoGgEd In"),
            Some(AccountMode::None)
        );
        assert_eq!(parse_account_mode(b"", b"Permission denied"), None);
    }

    #[test]
    fn windows_npm_finds_the_package_and_node_without_running_the_shim() {
        let folder = tempfile::tempdir().unwrap();
        let npm_dir = folder.path().join("npm");
        let node_dir = folder.path().join("nodejs");
        let script = npm_dir.join("node_modules/@openai/codex/bin/codex.js");
        let node = node_dir.join("node.exe");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::create_dir(&node_dir).unwrap();
        fs::write(npm_dir.join("codex.cmd"), "unused shim").unwrap();
        fs::write(&node, "").unwrap();
        let path = vec![npm_dir, node_dir];
        assert_eq!(windows_npm_entrypoint(&path), None);
        fs::write(&script, "").unwrap();
        assert_eq!(windows_npm_entrypoint(&path), Some((node.clone(), script)));
        fs::remove_file(node).unwrap();
        assert_eq!(windows_npm_entrypoint(&path), None);
    }

    #[test]
    fn missing_codex_has_no_models() {
        tauri::async_runtime::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let cli = CodexCli {
                executable: dir.path().join("missing-codex"),
                npm_entrypoint: None,
                path: Vec::new(),
            };
            let status = cli.status().await.unwrap();
            assert!(!status.installed);
            assert!(!status.logged_in);
            assert!(status.models.is_empty());
            assert!(status.reasoning_efforts.is_empty());
            assert_eq!(status.default_model, None);
        });
    }

    #[test]
    fn validates_safe_argument_characters() {
        for allowed in ["gpt-6.2-astra", "xhigh", "test_value-1"] {
            assert!(valid_option(allowed));
        }
        for disallowed in ["", "gpt 5", "\"high\"", "high\n", "gpt/5", "가", "a=b"] {
            assert!(!valid_option(disallowed));
        }
    }

    #[test]
    fn rejects_unverified_turn_usage() {
        let completed =
            r#"{"type":"turn.completed","usage":{"input_tokens":210,"output_tokens":14}}"#;
        for fixture in [
            "stdout diagnostic".to_owned(),
            r#"{"type":"turn.completed","usage":{"input_tokens":210}}"#.to_owned(),
            r#"{"type":"turn.completed","usage":{"input_tokens":0,"output_tokens":0}}"#.to_owned(),
            r#"{"type":"turn.completed","usage":{"input_tokens":-3,"output_tokens":14}}"#
                .to_owned(),
            format!("{completed}\n{completed}"),
        ] {
            assert_eq!(
                verified_usage(fixture.as_bytes()).unwrap_err().code,
                "usage_unavailable"
            );
        }
        let failed = format!("{{\"type\":\"turn.failed\"}}\n{completed}");
        assert_eq!(
            verified_usage(failed.as_bytes()).unwrap_err().code,
            "provider_error"
        );
        let reroute = r#"{"type":"item.completed","item":{"type":"error","message":"model rerouted: o3 -> o4-mini"}}"#;
        assert_eq!(
            verified_usage(format!("{reroute}\n{completed}").as_bytes())
                .unwrap_err()
                .code,
            "model_not_found"
        );
    }

    #[test]
    fn recommends_an_available_antigravity_mode() {
        let mut environment = AntigravityEnvironment::default();
        let unavailable = AntigravityEnvView::from(environment.clone());
        assert_eq!(unavailable.recommended_mode, None);
        assert!(!unavailable.agy_cli_found);
        environment.gemini_api_key_configured = true;
        let gemini = AntigravityEnvView::from(environment.clone());
        assert_eq!(
            gemini.recommended_mode,
            Some(AntigravityRuntimeMode::GeminiApiKey)
        );
        assert!(gemini.gemini_api_key_set);
        environment.python_sdk = Some("sdk".into());
        let sdk = AntigravityEnvView::from(environment.clone());
        assert_eq!(
            sdk.recommended_mode,
            Some(AntigravityRuntimeMode::PythonSdk)
        );
        assert!(sdk.python_sdk_found);
        environment.agy_path = Some("agy".into());
        let cli = AntigravityEnvView::from(environment);
        assert_eq!(cli.recommended_mode, Some(AntigravityRuntimeMode::CliAgy));
        assert!(cli.agy_cli_found);
    }

    #[cfg(unix)]
    fn mock_codex(dir: &std::path::Path) -> CodexCli {
        use std::os::unix::fs::PermissionsExt;

        let executable = dir.join("mock-codex");
        fs::write(
            &executable,
            r#"#!/bin/sh
state="$0.status"
show_status() {
    if [ -f "$1" ]; then /bin/cat "$1" >&2; exit; fi
    printf 'Not logged in\n' >&2
    exit 1
}
case "$1 $2" in
    '--version ') printf 'codex-cli 0.172.0\n'; exit ;;
    'login status') show_status "$state" ;;
    'logout ') /bin/rm -f "$state" "$state.file" "$state.keyring"; exit ;;
esac
if [ "$3" = login ]; then
    if [ "$4" = status ]; then
        case "$2" in
            'cli_auth_credentials_store="file"') show_status "$state.file" ;;
            'cli_auth_credentials_store="keyring"')
                if [ -f "$state.keyring-unavailable" ]; then
                    printf 'Error: failed to load CLI auth from keyring\n' >&2
                    exit 1
                fi
                show_status "$state.keyring" ;;
            *) exit 4 ;;
        esac
    fi
    printf 'Logged in using ChatGPT\n' > "$state"
    /bin/cp "$state" "$state.file"
    exit
fi
[ ! -e .git ] && [ ! -e AGENTS.md ] && [ -z "${OPENAI_API_KEY-}" ] || exit 2
while [ "$#" -gt 0 ]; do
    case "$1" in
        --output-last-message) shift; output="$1" ;;
        --json) json=yes ;;
        --model=*) model="$1" ;;
        model_reasoning_effort=*) effort="$1" ;;
        forced_login_method=*) mode="$1" ;;
        cli_auth_credentials_store=*) store="$1" ;;
        read-only) readonly=yes ;;
        --ignore-user-config) isolated=yes ;;
        --disable)
            shift
            case "$1" in
                shell_tool) shell_disabled=yes ;;
                unified_exec) exec_disabled=yes ;;
            esac ;;
        -) stdin=yes ;;
    esac
    shift
done
[ "$readonly:$isolated:$stdin:$shell_disabled:$exec_disabled" = yes:yes:yes:yes:yes ] || exit 3
printf 'stdout diagnostic\n'
printf 'stderr diagnostic\n' >&2
if [ "$json" = yes ] && [ -f "$state.reply" ]; then
    /bin/cat > /dev/null
    /bin/cat "$state.reply" > "$output"
else
    printf '%s\n%s\n%s\n%s\n' "$mode" "$store" "${model-none}" "${effort-none}" > "$output"
    /bin/cat >> "$output"
fi
if [ "$json" = yes ]; then
    case "$(/bin/cat "$state.events" 2>/dev/null)" in
        missing) exit ;;
        oversized) /usr/bin/head -c 8388609 /dev/zero; exit ;;
    esac
    printf '%s\n' '{"type":"item.completed","item":{"type":"reasoning","text":"internal diagnostic"}}'
    printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":210,"cached_input_tokens":50,"output_tokens":14}}'
fi
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        CodexCli {
            executable,
            npm_entrypoint: None,
            path: Vec::new(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn mock_cli_rechecks_auth_and_keeps_stdout_out_of_replies() {
        let dir = tempfile::tempdir().unwrap();
        let cli = mock_codex(dir.path());
        tauri::async_runtime::block_on(async {
            let file = dir.path().join("mock-codex.status.file");
            let keyring = dir.path().join("mock-codex.status.keyring");
            let keyring_unavailable = dir.path().join("mock-codex.status.keyring-unavailable");
            assert!(!cli.status().await.unwrap().logged_in);
            let logged_in = {
                let _account = ACCOUNT.write().await;
                let host = crate::native::NativeHost::open(
                    &dir.path().join("private/workspace.sqlite"),
                    None,
                    "http://127.0.0.1:1",
                )
                .unwrap();
                host.store.create_project("p", "Project").unwrap();
                host.store.select_model("p", "local-model", false).unwrap();
                let study_available = || {
                    host.snapshot(host.store.selection().unwrap())
                        .unwrap()
                        .capabilities
                        .autonomous_study
                };
                let status = remember_status(Some(&cli), cli.authenticate(true).await)
                    .await
                    .unwrap();
                assert!(last_known_chatgpt_ready());
                assert!(study_available());
                let error = remember_status(Some(&cli), Err("status unavailable".to_owned()))
                    .await
                    .unwrap_err();
                assert_eq!(error, "status unavailable");
                assert!(!last_known_chatgpt_ready());
                assert!(!study_available());
                let route = host.active_provider().unwrap();
                host.checked_models(&route, Ok(vec!["local-model".into()]))
                    .unwrap();
                assert!(study_available());
                host.checked_models(&route, Ok(vec!["different-model".into()]))
                    .unwrap();
                assert!(!study_available());
                status
            };
            assert_eq!(logged_in.version.as_deref(), Some("0.172.0"));
            assert_eq!(logged_in.models, MODELS);
            assert_eq!(logged_in.chatgpt_model(), Some(MODELS[0]));
            let provider = ChatGptCodexProvider {
                cli: Some(cli.clone()),
            };
            let caps = provider.negotiated_capabilities("o3").unwrap();
            assert!(caps.streaming());
            assert!(!caps.model_tools_verified());
            assert!(!caps.model_structured_output_verified());
            assert!(!caps.model_image_input_verified());
            assert!(provider.negotiated_capabilities("external-model").is_err());
            assert_eq!(provider.models().await.unwrap(), MODELS);
            let study: &dyn Provider = &provider;
            assert_eq!(study.id(), PROVIDER_ID);
            let request = ModelRequest {
                model: "o3".into(),
                messages: vec![
                    athena_core::Message::text(Role::System, "Return JSON"),
                    athena_core::Message::text(Role::Assistant, "Prior reply"),
                    athena_core::Message::text(Role::User, "다음 응답"),
                ],
                tools: vec![],
            };
            let mut deltas = Vec::new();
            let end = study
                .stream(&request, &mut |delta| {
                    deltas.push(delta);
                    Ok(())
                })
                .await
                .unwrap();
            assert!(end.tool_calls.is_empty());
            assert_eq!(
                end.usage,
                Usage {
                    input_tokens: Some(210),
                    output_tokens: Some(14)
                }
            );
            let [ModelDelta::Text(text)] = deltas.as_slice() else {
                panic!("expected one verified reply");
            };
            assert!(text.starts_with("forced_login_method=\"chatgpt\"\ncli_auth_credentials_store=\"file\"\n--model=o3\nmodel_reasoning_effort=\"medium\"\n"));
            assert!(!text.contains("diagnostic"));
            let (_, messages) = text.split_once("\n\n").unwrap();
            assert_eq!(
                serde_json::from_str::<Vec<athena_core::Message>>(messages).unwrap(),
                request.messages
            );
            let events_mode = dir.path().join("mock-codex.status.events");
            for (fixture, error) in [
                ("missing", "usage_unavailable"),
                ("oversized", "provider_error"),
            ] {
                fs::write(&events_mode, fixture).unwrap();
                let error_result = study
                    .stream(&request, &mut |_| panic!("unverified reply was emitted"))
                    .await
                    .unwrap_err();
                assert_eq!(error_result.code, error);
            }
            fs::remove_file(events_mode).unwrap();
            let reply = cli
                .turn(
                    logged_in.account_mode,
                    "-literal\n요청".into(),
                    Some("o3".into()),
                    Some("high".into()),
                )
                .await
                .unwrap();
            assert_eq!(
                reply.reply,
                "forced_login_method=\"chatgpt\"\ncli_auth_credentials_store=\"file\"\n--model=o3\nmodel_reasoning_effort=\"high\"\n-literal\n요청"
            );
            fs::write(&keyring_unavailable, "").unwrap();
            assert_eq!(
                cli.credential_store(AccountMode::Chatgpt).await.unwrap(),
                FILE_STORE
            );
            fs::remove_file(keyring_unavailable).unwrap();
            fs::copy(&file, &keyring).unwrap();
            let duplicate = {
                let _account = ACCOUNT.write().await;
                let status = remember_status(Some(&cli), cli.status().await)
                    .await
                    .unwrap();
                assert!(!last_known_chatgpt_ready());
                status
            };
            assert!(duplicate.logged_in);
            assert_eq!(duplicate.chatgpt_model(), None);
            assert!(duplicate
                .study_model
                .unwrap_err()
                .contains("both credential stores"));
            assert!(provider
                .models()
                .await
                .unwrap_err()
                .message
                .contains("both credential stores"));
            fs::remove_file(file).unwrap();
            fs::write(&keyring, "API key configured - ignored\n").unwrap();
            assert!(provider
                .models()
                .await
                .unwrap_err()
                .message
                .contains("Neither"));
            fs::copy(&keyring, dir.path().join("mock-codex.status")).unwrap();
            let api_key_status = cli.status().await.unwrap();
            assert_eq!(api_key_status.chatgpt_model(), None);
            assert_eq!(
                provider.models().await.unwrap_err().code,
                "invalid_credentials"
            );
            let error = study
                .stream(&request, &mut |_| panic!("API-key reply was emitted"))
                .await
                .unwrap_err();
            assert_eq!(error.code, "invalid_credentials");
            let mode = api_key_status.account_mode;
            let reply = cli.turn(mode, "hello".into(), None, None).await.unwrap();
            assert_eq!(
                reply.reply,
                "forced_login_method=\"api\"\ncli_auth_credentials_store=\"keyring\"\nnone\nnone\nhello"
            );
            assert_eq!(reply.model, None);
            assert_eq!(reply.reasoning_effort, None);
            assert_eq!(reply.exit_code, 0);
            let logged_out = cli.authenticate(false).await.unwrap();
            assert_eq!(logged_out.account_mode, AccountMode::None);
            assert!(logged_out.models.is_empty());
        });
    }

    #[cfg(unix)]
    #[test]
    fn study_wave_records_chatgpt_usage_when_public_queries_are_declined() {
        use crate::native::{provider_settings::StudyRoute, BoundModel, NativeHost};
        use athena_research::{
            autonomous::study::{
                state::{Limits, Status, Study},
                Runner,
            },
            intelligence::live::LiveClient,
        };
        use athena_runtime::chat_tools::approval::{
            ApprovalBroker, ApprovalFuture, ApprovalRequest,
        };
        use std::{future::ready, sync::Arc};

        struct UnusedToolApproval;
        impl ApprovalBroker for UnusedToolApproval {
            fn decide<'a>(&'a self, _: &'a ApprovalRequest) -> ApprovalFuture<'a> {
                panic!("discovery must stop before tool approval");
            }
        }

        tauri::async_runtime::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let cli = mock_codex(dir.path());
            cli.authenticate(true).await.unwrap();
            fs::write(
                dir.path().join("mock-codex.status.reply"),
                r#"{"queries":["surface electromyography fatigue","muscle activation signal analysis"]}"#,
            )
            .unwrap();
            let selected = BoundModel {
                model: "gpt-6-luna".into(),
                tools: false,
                reasoning_level: None,
            };
            let route = StudyRoute::ChatGptOAuth {
                default_model: selected.model.clone(),
                provider: Arc::new(ChatGptCodexProvider { cli: Some(cli) }),
            };
            let owner = NativeHost::with_launcher(
                &dir.path().join("private/workspace.sqlite"),
                None,
                Err(EngineError::new(
                    "provider_unavailable",
                    "Fixture launcher unavailable.",
                )),
            )
            .unwrap();
            let store = &owner.store;
            store.create_project("lab", "Lab").unwrap();
            store.create_session("lab", "study", "Study").unwrap();
            let reservation = route
                .reserve(&owner, "lab", "study", &selected)
                .await
                .unwrap();
            let limits = Limits::default();
            let mut study = Study::create(
                store,
                "lab",
                "study",
                "Study muscle fatigue",
                route.binding(),
                &selected.model,
                limits,
            )
            .unwrap();
            let literature = LiveClient::loopback("127.0.0.1:1".parse().unwrap()).unwrap();
            let runner = Runner {
                store,
                provider: route.adapter(),
                literature: &literature,
                run_id: &reservation.run,
                approval: Arc::new(UnusedToolApproval),
                blobs: None,
                observe_tool: &|_| panic!("discovery must stop before tool dispatch"),
            };
            let result = runner
                .advance(
                    &mut study,
                    &reservation.cancel,
                    |queries| {
                        assert_eq!(
                            queries,
                            [
                                "surface electromyography fatigue",
                                "muscle activation signal analysis"
                            ]
                        );
                        ready(Err(EngineError::new(
                            "approval_declined",
                            "Public search declined.",
                        )))
                    },
                    |_| {},
                )
                .await;
            assert_eq!(result.unwrap_err().code, "approval_declined");

            let checkpoint = Study::load(store, "lab", "study").unwrap().unwrap();
            assert_eq!(checkpoint.status, Status::Blocked);
            assert_eq!(
                checkpoint.reason.as_deref(),
                Some("Public search declined.")
            );
            assert_eq!(checkpoint.tokens_used, 224);
            assert_eq!(checkpoint.remaining_tokens(), limits.tokens - 224);
            assert!(checkpoint.active.is_empty());
            assert!(checkpoint.tasks.is_empty());
        });
    }
}
