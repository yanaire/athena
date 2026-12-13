use super::*;
use crate::{db::records, now};
use futures_util::StreamExt;
use std::path::Path;

mod claude;
mod hub;
pub(crate) use hub::protect;

const CHECK_TIMEOUT: Duration = Duration::from_secs(24);

// A failed handshake is not the same as failing to start the executable.
// Only fixed messages go to the requesting client, never CLI output or paths.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CheckFailure {
    Launch,
    Initialize,
    Timeout,
    Unavailable,
}

impl std::fmt::Display for CheckFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Launch => "Could not start Codex CLI. Check the executable and its permissions.",
            Self::Initialize => "Codex app-server did not complete initialization.",
            Self::Timeout => "Timed out while checking Codex app-server provider status.",
            Self::Unavailable => "Could not complete the Codex provider status check.",
        })
    }
}

impl CheckFailure {
    fn apply(self, item: &mut Value) {
        item["status"] = json!("error");
        item["message"] = json!(self.to_string());
        item["auth"] = json!({"status":"unknown"});
        if let Some(row) = item.as_object_mut() {
            row.remove("usageLimits");
        }
        if self == Self::Launch {
            item["installed"] = json!(false);
        }
        if self != Self::Initialize {
            item["version"] = Value::Null;
        }
    }
}

struct Instance {
    id: String,
    driver: String,
    profile: Value,
    identity: String,
    usage: bool,
    managed: bool,
}

impl Instance {
    fn new(host: &Host, settings: &Value, instance: &str) -> Result<Self> {
        let driver = providers::driver(settings, instance)?;
        let profile = providers::runtime(&host.state, settings, instance);
        let identity = identity(&driver, &profile);
        let managed = driver == "codex" && chatgpt::broker::managed(&profile);
        Ok(Self {
            id: instance.into(),
            driver,
            profile,
            identity,
            managed,
            usage: settings["providerInstances"][instance]["usageAccess"] == "allowed",
        })
    }
    fn version_key(&self) -> String {
        digest(json!([&self.driver, providers::binary(&self.driver, &self.profile)]).to_string())
    }
    fn explicit_check(&self, input: &Value) -> bool {
        self.driver == "codex"
            && !self.managed
            && input["instanceId"] == self.id
            && input["fresh"] == true
            && input["refreshModels"] == true
            && input["cwd"].is_null()
            && input["modelCatalogOnly"] != true
            && input["limitsOnly"] != true
            && input["omitProviders"] != true
            && input["reloadSecrets"] != true
    }
    fn check_key(&self) -> String {
        digest(json!([self.id, self.identity, self.profile, self.version_key()]).to_string())
    }
    fn codex_process(&self, host: &Host, folder: &Path) -> Result<Process> {
        ensure!(self.driver == "codex", "Only Codex supports this operation");
        let args = chatgpt::broker::args(host, &self.id, &self.profile)?;
        cli::Codex::launch(&self.profile, folder, &args)
    }
    async fn codex(&self, host: &Host, folder: &Path) -> Result<cli::Codex> {
        cli::Codex::initialize(self.codex_process(host, folder)?).await
    }
    async fn status(&self, host: &Host, opts: &Value) -> Result<()> {
        let folder = host.state.join("provider-setup");
        tokio::fs::create_dir_all(&folder).await?;
        let only_limits = opts["limitsOnly"] == true;
        let only_models = opts["modelCatalogOnly"] == true;
        if self.driver == "acpRegistry" && !only_limits {
            return acp::probe(host, &self.id, &self.profile, &folder).await;
        }
        if !only_limits
            && !only_models
            && matches!(
                self.driver.as_str(),
                "codex"
                    | "claudeAgent"
                    | "kiro"
                    | "pi"
                    | "muse"
                    | "cursor"
                    | "opencode"
                    | "antigravity"
                    | "fx"
            )
        {
            let probe = async {
                let process = Process::launch(
                    &self.driver,
                    &self.profile,
                    &folder,
                    &self.driver,
                    &["--version"],
                )?;
                let version = String::from_utf8(process.finish(65536).await?)?
                    .split_whitespace()
                    .find_map(|v| semver::Version::parse(v.trim_start_matches('v')).ok())
                    .context("Missing version")?;
                Ok::<_, anyhow::Error>(version.to_string())
            };
            if let Ok(Ok(version)) = tokio::time::timeout(Duration::from_secs(6), probe).await {
                host.database
                    .put("provider-version", &self.version_key(), &json!(version))?;
            }
        }
        match self.driver.as_str() {
            "codex" => {
                let stream = self
                    .codex_process(host, &folder)
                    .context(CheckFailure::Launch)?;
                let mut api = cli::Codex::initialize(stream)
                    .await
                    .context(CheckFailure::Initialize)?;
                if !only_models && !self.managed {
                    if !only_limits && let Ok(account) = api.account().await {
                        host.database
                            .put("provider-auth", &self.identity, &account)?;
                        if account["status"] == "unauthenticated" {
                            host.database.delete("provider-limits", &self.identity)?;
                        }
                    }
                    if let Ok(data) = api.rpc("account/rateLimits/read", Value::Null).await
                        && let Some(value) = limits::codex(&data, None)
                    {
                        host.database
                            .put("provider-limits", &self.identity, &value)?;
                    }
                }
                if !only_limits {
                    let mut models = vec![];
                    let mut cursor = Value::Null;
                    for _ in 0..12 {
                        let Ok(page) = api
                            .rpc(
                                "model/list",
                                json!({"limit":100,"cursor":cursor,"includeHidden":false}),
                            )
                            .await
                        else {
                            break;
                        };
                        for model in page["data"].as_array().into_iter().flatten().take(100) {
                            if model["hidden"] == true {
                                continue;
                            }
                            let Some(name) = model["id"]
                                .as_str()
                                .or(model["model"].as_str())
                                .filter(|s| s.len() <= 512)
                            else {
                                continue;
                            };
                            let label = model["displayName"]
                                .as_str()
                                .unwrap_or(name)
                                .chars()
                                .take(256)
                                .collect::<String>();
                            let mut entry = json!({"slug":name,"name":label});
                            if let Some(efforts) = model["supportedReasoningEfforts"].as_array() {
                                entry["efforts"] = json!(
                                    efforts
                                        .iter()
                                        .take(16)
                                        .filter_map(|e| e["reasoningEffort"].as_str())
                                        .collect::<Vec<_>>()
                                );
                            }
                            models.push(entry);
                        }
                        if !page["nextCursor"].is_string() || page["nextCursor"] == cursor {
                            break;
                        }
                        cursor = page["nextCursor"].clone();
                    }
                    if !models.is_empty() {
                        host.database
                            .put("model-catalog", &self.id, &json!(models))?;
                    }
                }
                api.done().await;
            }
            "claudeAgent" if !only_models => {
                if !only_limits {
                    let cmd = Process::launch(
                        &self.driver,
                        &self.profile,
                        &folder,
                        "claude",
                        &["auth", "status", "--json"],
                    )?;
                    if let Ok(result) = cmd.finish(262144).await
                        && let Ok(status) = serde_json::from_slice::<Value>(&result)
                    {
                        let mut account = json!({"status":if status["loggedIn"]==true{"authenticated"}else{"unauthenticated"},"canLogout":status["loggedIn"]==true});
                        if let Some(email) = status["email"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty() && s.len() <= 320)
                        {
                            account["email"] = json!(email);
                        }
                        host.database
                            .put("provider-auth", &self.identity, &account)?;
                    }
                }
                if self.usage {
                    let result = claude::read(host, self).await?;
                    host.database
                        .put("provider-limits", &self.identity, &result)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(crate) fn snapshot(
    host: &Host,
    settings: &Value,
    instance: &str,
    item: &mut Value,
) -> Result<()> {
    let Ok(entry) = Instance::new(host, settings, instance) else {
        return Ok(());
    };
    if entry.driver == "acpRegistry" {
        item["version"] = entry.profile["registryVersion"].clone();
    }
    if item["version"].is_null()
        && let Some(version) = host
            .database
            .record("provider-version", &entry.version_key())?
    {
        item["version"] = version;
    }
    if entry.driver == "claudeAgent" && !entry.usage {
        item["usageLimits"] = json!({"checkedAt":now(),"windows":[],"needsUsageAccess":true});
    } else if let Some(limits) = host.database.record("provider-limits", &entry.identity)? {
        item["usageLimits"] = limits;
    }
    Ok(())
}

async fn refresh(host: &Shared, input: &Value, manage: bool) -> Result<Value> {
    // This call itself publishes one config change. Discard an explicit
    // check if a settings edit or another refresh crossed it, even A→B→A.
    let expected = host.database.config_changes.borrow().wrapping_add(1);
    let settings = host.database.settings()?;
    let scope = input["instanceId"].as_str();
    let cwd = input["cwd"]
        .as_str()
        .map(|text| host.roots.resolve(Path::new(text)))
        .transpose()?;
    let items = host.providers()?;
    let providers = items
        .iter()
        .filter(|v| {
            v["enabled"] == true
                && v["installed"] == true
                && scope.is_none_or(|id| v["instanceId"] == id)
        })
        .filter_map(|v| Instance::new(host, &settings, v["instanceId"].as_str()?).ok())
        .collect::<Vec<_>>();
    let mut diagnostic = None;
    if manage {
        if scope.is_none() && cwd.is_none() {
            hub::refresh(host, &settings, input["reloadSecrets"] == true).await;
        }
        if let [p] = providers.as_slice()
            && p.explicit_check(input)
        {
            let key = p.check_key();
            let failure = match tokio::time::timeout(CHECK_TIMEOUT, p.status(host, input)).await {
                Err(_) => Some(CheckFailure::Timeout),
                // A local setup or cache failure is not a successful check.
                // Keep its OS error (which may include paths) off the wire.
                Ok(Err(e)) => Some(
                    e.downcast_ref::<CheckFailure>()
                        .copied()
                        .unwrap_or(CheckFailure::Unavailable),
                ),
                Ok(Ok(())) => None,
            };
            diagnostic = Some((key, failure));
        } else {
            futures_util::stream::iter(providers)
                .for_each_concurrent(4, |p| async move {
                    let _ = tokio::time::timeout(CHECK_TIMEOUT, p.status(host, input)).await;
                })
                .await;
        }
        host.database.config_changes.send_modify(|n| *n += 1);
    }
    let stale = || diagnostic.is_some() && *host.database.config_changes.borrow() != expected;
    if stale() || (input["omitProviders"] == true && scope.is_none() && cwd.is_none()) {
        return Ok(json!({"providers":[]}));
    }
    let mut list = host.providers()?;
    if let Some(id) = scope {
        list.retain(|v| v["instanceId"] == id);
    }
    // Never transfer an old result to a replacement profile. On failure
    // there is no usable skill snapshot, so do not scan the old home.
    if let Some((key, failure)) = &diagnostic {
        let [row] = list.as_mut_slice() else {
            return Ok(json!({"providers":[]}));
        };
        if row["installed"] != true
            || row["enabled"] != true
            || !Instance::new(
                host,
                &host.database.settings()?,
                required(row, "instanceId")?,
            )
            .is_ok_and(|p| p.explicit_check(input) && &p.check_key() == key)
        {
            return Ok(json!({"providers":[]}));
        }
        if let Some(problem) = failure {
            problem.apply(row);
            row["skills"] = json!([]);
            row["slashCommands"] = json!([]);
            if stale() {
                list.clear();
            }
            return Ok(json!({"providers":list}));
        }
    }
    for v in &mut list {
        if v["installed"] != true || v["enabled"] != true {
            continue;
        }
        let driver = required(v, "driver")?.to_owned();
        let profile = providers::runtime(&host.state, &settings, required(v, "instanceId")?);
        let mut commands = vec![];
        if input["usageLimitsCommand"] == true {
            commands.push(json!({"name":"usage-limits","description":"Show provider limits"}));
        }
        let folder = cwd.clone();
        let (global, workspace) = tokio::task::spawn_blocking(move || {
            let skills = |path| crate::mcp::skills::provider_skills(&driver, &profile, path);
            (skills(None), folder.as_deref().map(|p| skills(Some(p))))
        })
        .await?;
        if let Some(skills) = workspace {
            v["workspaceSnapshots"] =
                json!([{"cwd":cwd,"checkedAt":now(),"skills":skills,"slashCommands":commands}]);
        }
        v["skills"] = json!(global);
        v["slashCommands"] = json!(commands);
    }
    if stale() {
        list.clear();
    }
    Ok(json!({"providers":list}))
}

async fn feedback(host: &Host, input: &Value) -> Result<Value> {
    let thread = required(input, "threadId")?;
    let projection = host.database.detail(thread)?;
    let record = projection["projection"]["runs"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|run| run["providerThreadId"].is_string())
        .context("No native conversation in this thread")?;
    let id = required(record, "providerInstanceId")?;
    let entry = Instance::new(host, &host.database.settings()?, id)?;
    ensure!(
        entry.driver == "codex",
        "Thread feedback is available for Codex only"
    );
    let binding = projection["projection"]["providerThreads"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| {
            row["id"] == record["providerThreadId"]
                && row["appThreadId"] == thread
                && row["providerInstanceId"] == id
                && row["driver"] == "codex"
        })
        .context("Provider thread is no longer available")?;
    let native = required(&binding["nativeThreadRef"], "nativeId")?;
    let saved: String = host.database.read(|db| {
        Ok(db.query_row(
            "SELECT session FROM native_sessions WHERE thread=? AND provider=?",
            (thread, id),
            |r| r.get(0),
        )?)
    })?;
    ensure!(native == saved, "This provider session is no longer active");
    let mut params = json!({"classification":"bug","includeLogs":true,"threadId":native});
    if let Some(reason) = input["reason"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ensure!(reason.len() <= 16384, "Feedback message too long");
        params["reason"] = json!(reason);
    }
    let cwd = host.state.join("provider-setup");
    tokio::fs::create_dir_all(&cwd).await?;
    let mut api = entry.codex(host, &cwd).await?;
    let result = api.rpc("feedback/upload", params).await?;
    let report = required(&result, "threadId")?;
    api.done().await;
    Ok(json!({"feedbackId":report}))
}

struct Claim<'a> {
    host: &'a Host,
    key: String,
}
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.host.setup.redeeming.lock() {
            active.remove(&self.key);
        }
    }
}

async fn redeem(host: &Shared, input: &Value) -> Result<Value> {
    if input.get("sourceId").is_some() {
        return hub::consume(host, input).await;
    }
    let settings = host.database.settings()?;
    let entry = Instance::new(host, &settings, required(input, "instanceId")?)?;
    ensure!(
        !entry.managed && matches!(entry.driver.as_str(), "codex" | "claudeAgent"),
        "This provider does not support rate limit resets"
    );
    let key = &entry.identity;
    ensure!(
        host.setup
            .redeeming
            .lock()
            .map_err(|_| anyhow::anyhow!("Usage service unavailable"))?
            .insert(key.clone()),
        "This account already has a reset in progress"
    );
    let _claim = Claim {
        host,
        key: key.clone(),
    };
    let previous = host
        .database
        .record("provider-limits", key)?
        .unwrap_or(Value::Null);
    let credit = if entry.driver == "claudeAgent" {
        ensure!(entry.usage, "Allow usage access for this provider first");
        let block = &previous["resetCredits"];
        let id = input["creditId"]
            .as_str()
            .or_else(|| block["nextCreditId"].as_str());
        let Some(grant) = id.filter(|id| {
            block["options"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v["creditId"] == *id)
        }) else {
            return Ok(json!({"outcome":"noCredit"}));
        };
        Some(grant)
    } else {
        None
    };
    let account = host
        .database
        .record("provider-auth", key)?
        .unwrap_or(Value::Null);
    let claim_key = digest(json!([key, account["email"], credit]).to_string());
    let request = host
        .database
        .record("reset-request", &claim_key)?
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(id);
    host.database
        .put("reset-request", &claim_key, &json!(request))?;
    let result = if let Some(grant) = credit {
        claude::consume(host, &entry, grant, &request).await?
    } else {
        let folder = host.state.join("provider-setup");
        tokio::fs::create_dir_all(&folder).await?;
        let mut codex = entry.codex(host, &folder).await?;
        let result = codex
            .rpc(
                "account/rateLimitResetCredit/consume",
                json!({"idempotencyKey":request}),
            )
            .await?;
        required(&result, "outcome")?.to_string()
    };
    ensure!(
        matches!(
            result.as_str(),
            "reset" | "nothingToReset" | "alreadyRedeemed" | "noCredit"
        ),
        "Could not confirm the reset"
    );
    host.database.edit_records(|db| {
        records::delete(db, "reset-request", &claim_key)?;
        if let Some(mut data) = records::read(db, "provider-limits", key)? {
            data.as_object_mut()
                .context("Invalid limits record")?
                .remove("resetCredits");
            records::put(db, "provider-limits", key, &data)?;
        }
        Ok(())
    })?;
    host.database.config_changes.send_modify(|n| *n += 1);
    Ok(json!({"outcome":result}))
}

pub(crate) fn request<'a>(
    host: &'a Shared,
    method: &'a str,
    input: &'a Value,
    manage: bool,
) -> futures_util::future::BoxFuture<'a, Result<Value>> {
    Box::pin(dispatch(host, method, input, manage))
}

async fn dispatch(host: &Shared, method: &str, input: &Value, manage: bool) -> Result<Value> {
    let work = async {
        match method {
            "server.refreshProviders" => refresh(host, input, manage).await,
            "provider.uploadFeedback" => feedback(host, input)
                .await
                .map_err(|_| anyhow::anyhow!("Could not upload feedback to the provider")),
            "provider.consumeResetCredit" => {
                tokio::time::timeout(Duration::from_secs(32), redeem(host, input))
                    .await
                    .context("Usage reset timed out. Retry to check the same request.")?
            }
            _ => bail!("Unknown provider operation"),
        }
    };
    tokio::select! {
        _=host.shutdown.cancelled()=>bail!("Shutting down"),
        out=work=>out,
    }
}

#[cfg(test)]
mod status_tests;
