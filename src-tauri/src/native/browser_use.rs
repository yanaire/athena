//! Explicit, scoped actions in a disposable Chromium browser context.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::{
    env, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Semaphore,
    time::timeout,
};
use url::Url;

const WORKER_FILE: &str = "browser-use-agent.mjs";
const WORKER_SOURCE: &str = include_str!("../../../scripts/browser-use-agent.mjs");
const POLICY_NOTE: &str = "Runs in a fresh Playwright Chromium context for each action. Browser automation is limited to approved academic hosts and local test pages. No operating system controls.";
const ACADEMIC_HOSTS: &[&str] = &[
    "arxiv.org",
    "www.arxiv.org",
    "doi.org",
    "dx.doi.org",
    "pubmed.ncbi.nlm.nih.gov",
    "pmc.ncbi.nlm.nih.gov",
];
const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost"];
const MAX_URL_BYTES: usize = 8 * 1024;
const MAX_INPUT_BYTES: usize = 32 * 1024;
const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);
static WORKERS: Semaphore = Semaphore::const_new(2);

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Action {
    Navigate,
    ExtractPaper,
    Screenshot,
    Click,
    Type,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BrowserUseRequest {
    action: Action,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    selector: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allowed_hosts: Option<Vec<String>>,
}

#[derive(Serialize)]
pub(crate) struct BrowserUseStatus {
    available: bool,
    engine: &'static str,
    computer_use_os_control: bool,
    policy_note: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ComputerUsePolicy {
    BrowserSandboxedOnly,
}

#[derive(Deserialize)]
struct WorkerStatus {
    available: bool,
    error: Option<String>,
    #[serde(rename = "computerUsePolicy")]
    _policy: ComputerUsePolicy,
}

#[derive(Deserialize, Serialize)]
struct Link {
    text: String,
    url: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PaperMeta {
    title: Option<String>,
    authors: Vec<String>,
    #[serde(rename = "abstract")]
    abstract_: Option<String>,
    pdf_url: Option<String>,
    doi: Option<String>,
    arxiv_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct PaperSection {
    heading: String,
    text: String,
}

#[derive(Deserialize, Serialize)]
struct Paper {
    title: String,
    authors: Vec<String>,
    #[serde(rename = "abstract")]
    abstract_: String,
    sections: Vec<PaperSection>,
    url: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserUseResponse {
    ok: bool,
    url: String,
    title: String,
    text_excerpt: String,
    links: Vec<Link>,
    screenshot_base64: Option<String>,
    paper_meta: PaperMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    paper: Option<Paper>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    computer_use_policy: ComputerUsePolicy,
}

impl BrowserUseResponse {
    fn failure(url: String, error: &str, blocked: bool) -> Self {
        Self {
            ok: false,
            url,
            title: String::new(),
            text_excerpt: String::new(),
            links: Vec::new(),
            screenshot_base64: None,
            paper_meta: PaperMeta::default(),
            paper: None,
            blocked: blocked.then(|| "url_policy".into()),
            error: Some(error.into()),
            computer_use_policy: ComputerUsePolicy::BrowserSandboxedOnly,
        }
    }
}

fn validate_url(raw: &str, allowed_hosts: Option<&[String]>) -> Option<Url> {
    if raw.len() > MAX_URL_BYTES
        || raw.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        || raw.contains('\\')
    {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = match authority.split_once(':') {
        Some((host, port))
            if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            host
        }
        Some(_) => return None,
        None => authority,
    }
    .to_ascii_lowercase();
    let url = Url::parse(raw).ok()?;
    if url.host_str()? != host
        || authority.contains('@')
        || url.port() == Some(0)
        || url.as_str().len() > MAX_URL_BYTES
        || allowed_hosts.is_some_and(|hosts| !hosts.contains(&host))
    {
        return None;
    }
    if scheme.eq_ignore_ascii_case("http") && LOCAL_HOSTS.contains(&host.as_str()) {
        return Some(url);
    }
    (scheme.eq_ignore_ascii_case("https")
        && url.port().is_none()
        && ACADEMIC_HOSTS.contains(&host.as_str()))
    .then_some(url)
}

fn validate_request(request: &mut BrowserUseRequest) -> Result<(), (&'static str, bool)> {
    if let Some(hosts) = &mut request.allowed_hosts {
        let invalid = (
            "Use a subset of the approved academic and local test hosts.",
            true,
        );
        if hosts.len() > ACADEMIC_HOSTS.len() + LOCAL_HOSTS.len() {
            return Err(invalid);
        }
        for host in hosts {
            host.make_ascii_lowercase();
            if !ACADEMIC_HOSTS.contains(&host.as_str()) && !LOCAL_HOSTS.contains(&host.as_str()) {
                return Err(invalid);
            }
        }
    }
    request.url = validate_url(&request.url, request.allowed_hosts.as_deref())
        .ok_or((
            "Use an approved academic HTTPS address or a local HTTP test address.",
            true,
        ))?
        .into();
    let valid_selector = match (request.action, &request.selector) {
        (Action::Click | Action::Type, Some(selector)) => {
            !selector.trim().is_empty() && selector.len() <= 1024 && !selector.contains('\0')
        }
        (Action::Navigate | Action::ExtractPaper | Action::Screenshot, None) => true,
        _ => false,
    };
    if !valid_selector {
        return Err(("Click and type require a selector of at most 1 KiB.", false));
    }
    match (request.action, &request.text) {
        (Action::Type, Some(text)) if text.len() <= 8192 => Ok(()),
        (Action::Navigate | Action::ExtractPaper | Action::Screenshot | Action::Click, None) => {
            Ok(())
        }
        _ => Err(("Type requires text of at most 8 KiB.", false)),
    }
}

fn find_node() -> Option<PathBuf> {
    let name = format!("node{}", env::consts::EXE_SUFFIX);
    let path = env::var_os("PATH").unwrap_or_default();
    let folders = env::split_paths(&path);
    #[cfg(unix)]
    let folders = folders
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    #[cfg(windows)]
    let folders =
        folders.chain(env::var_os("ProgramFiles").map(|path| PathBuf::from(path).join("nodejs")));
    folders
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| {
            let Ok(metadata) = candidate.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return false;
                }
            }
            metadata.is_file()
        })
}

fn worker_path(app: &AppHandle) -> Option<PathBuf> {
    let bundled = app
        .path()
        .resource_dir()
        .ok()
        .map(|resources| resources.join("host/browser-use").join(WORKER_FILE));
    bundled.filter(|path| path.is_file()).or_else(|| {
        let development = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../scripts")
            .join(WORKER_FILE);
        (cfg!(debug_assertions) && development.is_file()).then_some(development)
    })
}

async fn run_worker(
    app: &AppHandle,
    input: Option<Vec<u8>>,
    max_output: u64,
) -> Result<Vec<u8>, &'static str> {
    let _permit = WORKERS.try_acquire().map_err(|_| "Browser use is busy.")?;
    let node = find_node().ok_or("Install Node.js to use Playwright Chromium.")?;
    let work = tempfile::tempdir().map_err(|_| "Could not prepare the browser worker.")?;
    let (worker, embedded) = match worker_path(app) {
        Some(path) => (path, false),
        None => {
            let path = work.path().join(WORKER_FILE);
            std::fs::write(&path, WORKER_SOURCE)
                .map_err(|_| "Could not prepare the browser worker.")?;
            (path, true)
        }
    };
    let mut command = Command::new(node);
    command.arg(worker).env_clear().current_dir(work.path());
    if embedded {
        command.env("ATHENA_BROWSER_USE_EMBEDDED", "1");
    }
    for name in [
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "TEMP",
        "TMP",
        "TMPDIR",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "PLAYWRIGHT_BROWSERS_PATH",
        "ATHENA_TEST_CHROMIUM",
    ] {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    for name in ["PATH", "NODE_PATH"] {
        if let Some(value) = env::var_os(name) {
            let absolute = env::split_paths(&value).filter(|dir| dir.is_absolute());
            if let Ok(paths) = env::join_paths(absolute) {
                command.env(name, paths);
            }
        }
    }
    if input.is_none() {
        command.arg("--status");
    }
    capture(command, input, max_output, WORKER_TIMEOUT).await
}

async fn capture(
    mut command: Command,
    input: Option<Vec<u8>>,
    max_output: u64,
    duration: Duration,
) -> Result<Vec<u8>, &'static str> {
    let child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    child.process_group(0);
    let mut child = child
        .spawn()
        .map_err(|_| "Could not start the browser worker.")?;
    let stdin = child.stdin.take();
    let mut stdout = child
        .stdout
        .take()
        .expect("browser worker stdout is piped")
        .take(max_output + 1);
    let result = timeout(duration, async {
        let write = async {
            if let Some((mut stdin, bytes)) = stdin.zip(input) {
                stdin.write_all(&bytes).await?;
            }
            Ok::<(), io::Error>(())
        };
        let read = async {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).await?;
            if bytes.len() as u64 > max_output {
                return Err(io::Error::other(
                    "browser worker response exceeded its limit",
                ));
            }
            Ok(bytes)
        };
        let (_, output) = tokio::try_join!(write, read)?;
        let status = child.wait().await?;
        if !status.success() {
            return Err(io::Error::other("browser worker exited unsuccessfully"));
        }
        Ok::<Vec<u8>, io::Error>(output)
    })
    .await;
    drop(stdout);
    match result {
        Ok(Ok(bytes)) => Ok(bytes),
        failure => {
            stop_worker(&mut child).await;
            if failure.is_err() {
                Err("The browser worker timed out.")
            } else {
                Err("The browser worker could not return a bounded response.")
            }
        }
    }
}

async fn stop_worker(child: &mut Child) {
    if let Some(pid) = child.id() {
        #[cfg(unix)]
        {
            let group = format!("-{pid}");
            let signal = |name: &'static str| {
                let mut kill = Command::new("/bin/kill");
                kill.args([name, "--", &group])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                async move { timeout(Duration::from_millis(250), kill.status()).await }
            };
            let _ = signal("-TERM").await;
            // Reap after signaling the group so its ID cannot be recycled between signals.
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = signal("-KILL").await;
        }
        #[cfg(windows)]
        if let Some(system) = env::var_os("SYSTEMROOT")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            let mut kill = Command::new(system.join("System32/taskkill.exe"));
            kill.args(["/F", "/T", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let _ = timeout(Duration::from_secs(1), kill.status()).await;
        }
    }
    let _ = timeout(Duration::from_secs(1), child.kill()).await;
}

#[tauri::command]
pub(crate) async fn browser_use_status(app: AppHandle) -> Result<BrowserUseStatus, String> {
    let probe = run_worker(&app, None, 4096).await.and_then(|output| {
        serde_json::from_slice::<WorkerStatus>(&output)
            .map_err(|_| "The browser worker returned an invalid status.")
    });
    let (available, detail) = match probe {
        Ok(probe) => (probe.available, probe.error.filter(|_| !probe.available)),
        Err(error) => (false, Some(error.into())),
    };
    let policy_note = match detail {
        Some(detail) => format!("{POLICY_NOTE} {detail}"),
        None => POLICY_NOTE.into(),
    };
    Ok(BrowserUseStatus {
        available,
        engine: "playwright-chromium",
        computer_use_os_control: false,
        policy_note,
    })
}

#[tauri::command]
pub(crate) async fn browser_use_execute_action(
    app: AppHandle,
    mut request: BrowserUseRequest,
) -> Result<BrowserUseResponse, String> {
    if let Err((error, blocked)) = validate_request(&mut request) {
        let url = if blocked { String::new() } else { request.url };
        return Ok(BrowserUseResponse::failure(url, error, blocked));
    }
    let input = match serde_json::to_vec(&request) {
        Ok(input) if input.len() <= MAX_INPUT_BYTES => input,
        _ => return Err("The browser request exceeds 32 KiB.".into()),
    };
    let output = run_worker(&app, Some(input), MAX_OUTPUT_BYTES).await?;
    serde_json::from_slice(&output).map_err(|_| "The browser worker returned invalid JSON.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_only_exact_authorities_and_narrows_public_hosts() {
        for url in [
            "https://arxiv.org/abs/2310.01234",
            "https://PubMed.NCBI.NLM.NIH.GOV:443/1/?term=a",
            "http://localhost",
            "http://127.0.0.1:4321/test",
        ] {
            assert!(validate_url(url, None).is_some(), "{url}");
        }
        for url in [
            "https://arxiv.org.evil.example/test",
            "https://arxiv.org.:443/",
            "https://arxiv.org:444/test",
            "https://@arxiv.org/",
            "https://research:secret@arxiv.org/",
            "https://%61rxiv.org/",
            "http://arxiv.org/",
            "http://127.1:4321/",
            "http://2130706433:4321/",
            "http://localhost:0/",
            "http://localhost:/",
            "http://[::1]:4321/",
            "http://tauri.localhost/",
            "http://localhost.evil.example/",
            "https://127.0.0.1/",
            "file:///private/data",
            "javascript:alert(1)",
        ] {
            assert!(validate_url(url, None).is_none(), "{url}");
        }
        let arxiv = ["arxiv.org".to_owned()];
        assert!(validate_url("https://doi.org/", Some(&arxiv)).is_none());
        assert!(validate_url("http://localhost/", Some(&arxiv)).is_none());
        assert!(validate_url("http://localhost/", Some(&["localhost".into()])).is_some());
        assert!(validate_url("http://localhost/", Some(&[])).is_none());
    }

    #[test]
    fn validates_action_arguments_and_serializes_worker_contract() {
        let mut request: BrowserUseRequest = serde_json::from_value(json!({
            "action": "type",
            "url": "https://arxiv.org/",
            "selector": "#search",
            "text": "",
            "allowedHosts": ["ARXIV.ORG"],
        }))
        .unwrap();
        assert!(validate_request(&mut request).is_ok());
        assert_eq!(
            serde_json::to_value(&request).unwrap()["allowedHosts"],
            json!(["arxiv.org"])
        );
        request.text = Some("가".repeat(3000));
        assert!(validate_request(&mut request).is_err());
        request.text = None;
        assert!(validate_request(&mut request).is_err());
        request.action = Action::Navigate;
        assert!(validate_request(&mut request).is_err());
        request.selector = None;
        request.allowed_hosts = Some(vec!["unapproved.example".into()]);
        assert!(validate_request(&mut request).is_err());
        let failure = BrowserUseResponse::failure(String::new(), "blocked", true);
        let failure = serde_json::to_value(failure).unwrap();
        assert_eq!(failure["blocked"], "url_policy");
        assert_eq!(failure["computerUsePolicy"], "browser_sandboxed_only");
        assert!(failure["paperMeta"].get("abstract").is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn captures_stdin_and_bounds_stdout_and_worker_lifetime() {
        let command = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            command
        };
        let second = Duration::from_secs(1);
        let echo = capture(command("/bin/cat"), Some(b"{}".to_vec()), 2, second).await;
        assert_eq!(echo.unwrap(), b"{}");
        let oversized = capture(command("printf 12345"), None, 4, second).await;
        assert_eq!(
            oversized.unwrap_err(),
            "The browser worker could not return a bounded response."
        );
        let failed = capture(command("printf '{}'; exit 1"), None, 2, second).await;
        assert!(failed.is_err());
        let stalled = capture(
            command("/bin/sleep 10"),
            Some(vec![0; 1024 * 1024]),
            4,
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(stalled.unwrap_err(), "The browser worker timed out.");
    }
}
