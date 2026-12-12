//! The login supervisor owns provider subprocesses, interaction IDs and bounded
//! response queues. Login links, device codes and form answers live only here.
use crate::{
    Host, Shared, config::providers, digest, id, required, timestamp, worker::protocol::Process,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Mutex,
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

pub(crate) mod acp;
pub(crate) mod chatgpt;
mod cli;
pub(crate) mod install;
pub(crate) mod limits;
pub(crate) mod operations;
mod releases;
pub(crate) use releases::available as can_install;

#[derive(Default)]
pub(crate) struct Registry {
    inner: Mutex<Store>,
    redeeming: Mutex<std::collections::HashSet<String>>,
    chatgpt_locks: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    install: Mutex<install::Installations>,
    acp_install: tokio::sync::Mutex<()>,
    acp_session: tokio::sync::Mutex<()>,
    notify: Notify,
    pub changes: watch::Sender<u64>,
}
#[derive(Default)]
struct Store {
    states: HashMap<String, Entry>,
    jobs: VecDeque<Job>,
}
struct Entry {
    owner: String,
    snapshot: Value,
    identity: String,
    running: Option<Live>,
}
struct Live {
    send: mpsc::Sender<Value>,
    cancel: CancellationToken,
}
struct Job {
    instance: String,
    transfer: Value,
    notice: Option<String>,
    key: String,
    op: String,
    driver: String,
    profile: Value,
    method: String,
    local: bool,
    stop: CancellationToken,
    receive: mpsc::Receiver<Value>,
}

pub(super) fn can_login(driver: &str) -> bool {
    matches!(driver, "codex" | "claudeAgent" | "acpRegistry")
}
fn methods(driver: &str) -> Value {
    match driver {
        "codex" => json!([
            {"id":"chatgpt","name":"ChatGPT account","type":"agent","description":null},
            {"id":"apiKey","name":"API key","type":"credentials","description":null}
        ]),
        "claudeAgent" => json!([
            {"id":"claudeai","name":"Claude.ai","type":"agent","description":null},
            {"id":"console","name":"Anthropic Console","type":"agent","description":null},
            {"id":"sso","name":"Single sign-on","type":"agent","description":null}
        ]),
        _ => json!([]),
    }
}

pub(super) fn identity(driver: &str, profile: &Value) -> String {
    if driver == "acpRegistry" {
        return digest(
            json!([
                driver,
                profile["_instanceId"],
                profile["source"],
                profile["agentId"],
                profile["commandPath"],
                profile["commandArgs"],
                profile["environment"]
            ])
            .to_string(),
        );
    }
    let variable = match driver {
        "codex" => "CODEX_HOME",
        "claudeAgent" => "CLAUDE_CONFIG_DIR",
        "pi" => "PI_CODING_AGENT_DIR",
        "opencode" => "OPENCODE_CONFIG_DIR",
        "muse" => "MUSE_HOME",
        _ => "HOME",
    };
    let home = profile["environment"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|item| item["name"] == variable)
        .and_then(|v| v["value"].as_str())
        .or_else(|| {
            profile["homePath"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
        })
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(variable).map(PathBuf::from));
    let home = home.map(|path| {
        let path = if let Ok(rest) = path.strip_prefix("~") {
            std::env::home_dir().unwrap_or_default().join(rest)
        } else {
            path
        };
        path.canonicalize().unwrap_or(path)
    });
    digest(json!([driver, home]).to_string())
}

fn initial(instance: &str, driver: &str) -> Value {
    json!({"instanceId":instance,"phase":"idle","flowId":null,"authorizationUrl":null,
        "interaction":null,"expiresAt":null,"message":null,"credentialOwner":"provider","methods":methods(driver)})
}

fn clear(snapshot: &mut Value, phase: &str) {
    snapshot["phase"] = json!(phase);
    snapshot["interaction"] = Value::Null;
    snapshot["authorizationUrl"] = Value::Null;
    if !matches!(phase, "waiting" | "verifying") {
        snapshot["expiresAt"] = Value::Null;
    }
}

impl Registry {
    fn signal(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }
    fn change(&self, job: &Job, alter: impl FnOnce(&mut Entry)) -> Result<()> {
        let mut store = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("Setup state unavailable"))?;
        let entry = store.states.get_mut(&job.key).context("Setup expired")?;
        ensure!(
            entry.snapshot["flowId"] == job.op && entry.running.is_some(),
            "Setup expired"
        );
        alter(entry);
        self.signal();
        Ok(())
    }
}

impl Host {
    pub(crate) fn provider_setup(&self, method: &str, input: &Value, owner: &str) -> Result<Value> {
        let instance = if method == "server.updateProvider" && input["instanceId"].is_null() {
            required(input, "provider")?
        } else {
            required(input, "instanceId")?
        };
        let settings = self.database.settings()?;
        ensure!(
            providers::built_in(instance) || settings["providerInstances"][instance].is_object(),
            "Unknown provider instance"
        );
        let driver = settings["providerInstances"][instance]["driver"]
            .as_str()
            .unwrap_or(instance);
        crate::policy::check_driver(driver)?;
        if method.starts_with("provider.install.") || method == "server.updateProvider" {
            ensure!(
                method != "server.updateProvider" || input["provider"] == driver,
                "Provider type mismatch"
            );
            return self.install_request(
                method,
                input,
                driver,
                &providers::config(&settings, instance),
            );
        }
        let profile = providers::runtime(&self.state, &settings, instance);
        let managed = driver == "codex" && chatgpt::broker::managed(&profile);
        if method.starts_with("provider.chatgpt.") {
            ensure!(managed, "Select managed Codex for this account");
        }
        if method == "provider.chatgpt.reconnect-profile" {
            return chatgpt::reconnect(self, instance, input);
        }
        let mut base = initial(instance, driver);
        if driver == "acpRegistry" {
            base["methods"] = acp::methods(self, &profile)?;
        }
        if managed {
            base["methods"] = chatgpt::methods(self, instance)?;
            base["credentialOwner"] = json!("t3");
        }
        let auth = identity(driver, &profile);
        let key = format!("auth:{instance}");
        let mut store = self
            .setup
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("Setup state unavailable"))?;
        let active = store
            .states
            .get(&key)
            .filter(|e| e.identity == auth && e.owner == owner);
        if method == "provider.auth.subscribe" {
            let Some(entry) = active else {
                return Ok(base);
            };
            let mut snapshot = entry.snapshot.clone();
            snapshot["methods"] = base["methods"].clone();
            return Ok(snapshot);
        }
        if matches!(
            method,
            "provider.auth.cancel" | "provider.auth.respond" | "provider.auth.complete"
        ) {
            let flow = required(input, "flowId")?;
            let entry = store
                .states
                .get_mut(&key)
                .filter(|e| e.owner == owner && e.identity == auth && e.snapshot["flowId"] == flow)
                .context("Sign-in has expired")?;
            let live = entry.running.as_ref().context("Sign-in has ended")?;
            if method == "provider.auth.cancel" {
                live.cancel.cancel();
                clear(&mut entry.snapshot, "cancelled");
            } else {
                ensure!(
                    entry.snapshot["phase"] == "waiting" && !live.cancel.is_cancelled(),
                    "Sign-in is not waiting for a response"
                );
                let interaction = &entry.snapshot["interaction"];
                let mut once = true;
                let answer = if method == "provider.auth.complete" {
                    ensure!(
                        interaction["type"] == "browser" && interaction["acceptsCallback"] == true,
                        "Sign-in does not accept a callback"
                    );
                    let code = required(input, "callbackUrl")?.trim();
                    ensure!(
                        code.len() <= if driver == "claudeAgent" { 4096 } else { 16384 }
                            && !code.contains(char::is_whitespace),
                        "Invalid sign-in code"
                    );
                    if managed {
                        chatgpt::validate_input(interaction, code).map_err(|_| {
                            anyhow::anyhow!("This redirect does not match the active sign-in")
                        })?;
                    }
                    json!({"callback":code})
                } else {
                    let response = &input["response"];
                    ensure!(
                        interaction["id"] == required(input, "interactionId")?
                            && interaction["type"] == required(response, "type")?,
                        "Stale sign-in form"
                    );
                    match required(response, "type")? {
                        "credentials" => {
                            let fields =
                                interaction["fields"].as_array().context("Invalid form")?;
                            let values = response["values"]
                                .as_object()
                                .context("Missing credentials")?;
                            ensure!(
                                values.len() == fields.len()
                                    && fields.iter().all(|field| values
                                        .get(field["name"].as_str().unwrap_or_default())
                                        .and_then(Value::as_str)
                                        .is_some_and(|s| !s.trim().is_empty()
                                            && s.len() <= 16384
                                            && !s.contains('\0'))),
                                "Complete each field"
                            );
                        }
                        "browser" => ensure!(
                            interaction["requiresConsent"] == true
                                && matches!(
                                    response["action"].as_str(),
                                    Some("accept" | "decline")
                                ),
                            "Invalid sign-in consent"
                        ),
                        "terminal" => {
                            ensure!(
                                response["data"].as_str().is_some_and(|s| s.len() <= 16384),
                                "Invalid terminal response"
                            );
                            once = false;
                        }
                        _ => bail!("Unsupported sign-in interaction"),
                    }
                    response.clone()
                };
                live.send
                    .try_send(answer)
                    .map_err(|_| anyhow::anyhow!("Sign-in is no longer accepting this response"))?;
                if once {
                    clear(&mut entry.snapshot, "verifying");
                }
            }
            self.setup.signal();
            return Ok(entry.snapshot.clone());
        }
        ensure!(
            can_login(driver),
            "This provider manages sign-in externally"
        );
        ensure!(
            managed || providers::binary(driver, &profile).is_some(),
            "Install the provider first"
        );
        ensure!(
            store.states.values().all(|e| e.running.is_none()
                || e.identity != auth && e.snapshot["instanceId"] != instance),
            "A sign-in for this account is already running"
        );
        ensure!(
            store
                .states
                .values()
                .filter(|e| e.running.is_some())
                .count()
                < 16,
            "Too many active sign-in attempts"
        );
        let mut snapshot = base;
        let action = match method {
            "provider.auth.start" => {
                providers::driver(&settings, instance)?;
                let choice = input["methodId"]
                    .as_str()
                    .or_else(|| snapshot["methods"][0]["id"].as_str())
                    .context("Choose a sign-in method")?;
                ensure!(
                    snapshot["methods"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v["id"] == choice),
                    "Unknown sign-in method"
                );
                choice.to_owned()
            }
            "provider.auth.logout" => "logout".to_owned(),
            "provider.auth.removeMethod" if managed => {
                let id = required(input, "methodId")?;
                ensure!(
                    snapshot["methods"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v["id"] == id && v["canRemove"] == true),
                    "Only incomplete registrations may be removed"
                );
                format!(
                    "remove:{}",
                    id.strip_prefix("chatgpt-profile:")
                        .context("Unknown registration")?
                )
            }
            "provider.chatgpt.import-profile" if managed => {
                let c = &input["profile"]["credentials"];
                ensure!(
                    c["clientId"].is_string()
                        && c["clientId"] == input["profile"]["registration"]["clientId"]
                        && c["expiresAt"]
                            .as_i64()
                            .is_some_and(|t| t > chrono::Utc::now().timestamp_millis()),
                    "Invalid or expired connection"
                );
                "import".to_owned()
            }
            _ => bail!("Unsupported provider setup operation"),
        };
        let op = id();
        let stop = self.shutdown.child_token();
        let (send, receive) = mpsc::channel(32);
        snapshot["phase"] = json!("starting");
        snapshot["flowId"] = json!(op);
        snapshot["expiresAt"] = json!(timestamp(
            time::OffsetDateTime::now_utc() + time::Duration::minutes(15)
        ));
        let live = Live {
            send,
            cancel: stop.clone(),
        };
        store.states.insert(
            key.clone(),
            Entry {
                owner: owner.into(),
                snapshot: snapshot.clone(),
                running: Some(live),
                identity: auth,
            },
        );
        store.jobs.push_back(Job {
            key,
            op,
            instance: instance.into(),
            notice: None,
            transfer: if action == "import" {
                input["profile"].clone()
            } else {
                Value::Null
            },
            driver: driver.into(),
            profile,
            method: action,
            local: input["callbackMode"] == "server",
            stop,
            receive,
        });
        self.setup.notify.notify_one();
        self.setup.signal();
        Ok(snapshot)
    }
}

impl Job {
    fn wait(&self, host: &Host, interaction: Value) -> Result<()> {
        ensure!(!self.stop.is_cancelled(), "Sign-in cancelled");
        host.setup.change(self, |entry| {
            if entry.snapshot["phase"] != "cancelled" {
                entry.snapshot["phase"] = json!("waiting");
                entry.snapshot["authorizationUrl"] = interaction["url"].clone();
                entry.snapshot["interaction"] = interaction;
            }
        })
    }
    fn verifying(&self, host: &Host) -> Result<()> {
        ensure!(!self.stop.is_cancelled(), "Sign-in cancelled");
        host.setup
            .change(self, |e| clear(&mut e.snapshot, "verifying"))
    }
    async fn answer(&mut self) -> Result<Value> {
        self.receive.recv().await.context("Sign-in cancelled")
    }
    async fn run(mut self, host: Shared) {
        let token = self.stop.clone();
        let path = host.state.join("provider-setup");
        let login = async {
            ensure!(!self.stop.is_cancelled(), "Cancelled");
            if self.driver == "codex" && chatgpt::broker::managed(&self.profile) {
                return chatgpt::run(&mut self, &host).await;
            }
            tokio::fs::create_dir_all(&path).await?;
            match self.driver.as_str() {
                "acpRegistry" => acp::run(&mut self, &host, &path).await,
                "codex" => cli::codex(&mut self, &host, &path).await,
                "claudeAgent" => cli::claude(&mut self, &host, &path).await,
                _ => bail!("Unsupported sign-in"),
            }
        };
        let outcome = {
            tokio::pin!(login);
            tokio::select! {
                biased;
                _=token.cancelled()=>{
                    // Give browser-based providers a chance to cancel the pending
                    // flow at the source. Process drop is the bounded fallback.
                    let _=tokio::time::timeout(Duration::from_millis(120),&mut login).await;
                    None
                }
                result=tokio::time::timeout(Duration::from_secs(900),&mut login)=>Some(result),
            }
        };
        let mut phase = "cancelled";
        let mut message = Value::Null;
        if let Some(result) = outcome {
            if let Ok(Ok(ref account)) = result {
                if host
                    .database
                    .put(
                        "provider-auth",
                        &identity(&self.driver, &self.profile),
                        account,
                    )
                    .is_ok()
                {
                    phase = "succeeded";
                    message = json!(self.notice);
                } else {
                    phase = "failed";
                    message = json!("Could not save account status");
                }
            } else {
                phase = "failed";
                message = json!(if result.is_err() {
                    "Sign-in timed out"
                } else if self.method == "logout" {
                    "Sign-out failed"
                } else {
                    "Provider could not verify sign-in. Try again."
                });
            }
        }
        let _ = host.setup.change(&self, |e| {
            clear(&mut e.snapshot, phase);
            e.snapshot["message"] = message;
            e.running = None;
        });
        host.database.config_changes.send_modify(|n| *n += 1);
    }
}

pub(crate) async fn service(host: Shared) {
    let mut active = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            _=host.setup.notify.notified()=>{
                install::drain(&host,&mut active);
                let jobs=host.setup.inner.lock().map(|mut store|std::mem::take(&mut store.jobs)).unwrap_or_default();
                for job in jobs{active.spawn(job.run(host.clone()));}
            }
            Some(_)=active.join_next(),if !active.is_empty()=>{}
        }
    }
    while active.join_next().await.is_some() {}
}

pub(crate) async fn update_provider(host: &Shared, input: &Value, owner: &str) -> Result<Value> {
    let mut watch = host.setup.changes.subscribe();
    let start = host.provider_setup("server.updateProvider", input, owner)?;
    let instance = input["instanceId"]
        .as_str()
        .unwrap_or(required(input, "provider")?);
    loop {
        let snapshot = host.provider_setup(
            "provider.install.subscribe",
            &json!({"instanceId":instance}),
            owner,
        )?;
        ensure!(
            snapshot["operationId"] == start["operationId"],
            "Installation replaced"
        );
        match snapshot["phase"].as_str() {
            Some("succeeded") => return Ok(json!({"providers":host.providers()?})),
            Some("cancelled") => bail!("Update cancelled"),
            Some("failed") => bail!(
                "{}",
                snapshot["message"].as_str().unwrap_or("Update failed")
            ),
            _ => watch.changed().await?,
        }
    }
}
