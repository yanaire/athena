//! Managed connections are scoped to one provider instance. The browser
//! receives status and account labels, never the saved bearer or refresh token.
use super::*;
use crate::vault;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use url::Url;
pub(crate) mod broker;
mod flow;
mod oidc;
pub(crate) use flow::validate_input;
use oidc::Provider;

#[derive(Serialize, Deserialize, Default)]
struct Profiles {
    active: Option<String>,
    registrations: Vec<Value>,
    sessions: Vec<Value>,
}

fn key(instance: &str) -> String {
    format!("codex-chatgpt/{instance}")
}
fn registered(profile: &Value) -> Result<&str> {
    oidc::client_id(required(profile, "clientId")?)
}

impl Profiles {
    fn load(host: &Host, instance: &str) -> Result<Self> {
        let raw = host
            .database
            .read(|db| vault::get(host, db, &key(instance)))?;
        Ok(raw
            .map(|data| serde_json::from_str(&data))
            .transpose()?
            .unwrap_or_default())
    }
    fn save(&self, host: &Host, instance: &str) -> Result<()> {
        let value = serde_json::to_string(self)?;
        host.database.edit_records(|db| {
            if self.registrations.is_empty() {
                vault::remove(db, &key(instance))
            } else {
                vault::set(host, db, &key(instance), &value)
            }
        })
    }
    fn active(&self) -> Option<&Value> {
        let id = self.active.as_deref()?;
        self.sessions.iter().find(|v| v["clientId"] == id)
    }
    fn reconnect(&self, method: &str) -> Result<Value> {
        if method == "chatgpt-change-account" {
            return Ok(Value::Null);
        }
        let entry = if let Some(client) = method.strip_prefix("chatgpt-profile:") {
            self.registrations
                .iter()
                .find(|v| v["clientId"] == client)
                .context("Unknown ChatGPT profile")?
        } else {
            ensure!(method == "chatgpt", "Unknown ChatGPT method");
            let Some(last) = self.registrations.first() else {
                return Ok(Value::Null);
            };
            last
        };
        let mut result = entry.clone();
        if let Some(idt) = self
            .sessions
            .iter()
            .find(|s| s["clientId"] == entry["clientId"])
            .and_then(|s| s["idToken"].as_str())
        {
            result["idTokenHint"] = json!(idt);
        }
        Ok(result)
    }

    fn can_remove(&self, entry: &Value) -> bool {
        entry["subject"].is_null()
            && !self
                .sessions
                .iter()
                .any(|v| v["clientId"] == entry["clientId"])
    }

    fn methods(&self) -> Value {
        let mut items = vec![
            json!({"id":"chatgpt","name":"Sign in with ChatGPT","description":null,"type":"agent"}),
            json!({"id":"chatgpt-change-account","name":"Use a different ChatGPT account","description":null,"type":"agent"}),
        ];
        if let Some(email) = self.registrations.first().and_then(|v| v["email"].as_str()) {
            items[0]["accountEmail"] = json!(email);
        }
        for entry in self.registrations.iter().take(30) {
            let Some(client) = entry["clientId"].as_str() else {
                continue;
            };
            let name = entry["email"].as_str().unwrap_or("ChatGPT account");
            let mut item = json!({"id":format!("chatgpt-profile:{client}"),"canRemove":self.can_remove(entry),
                "name":format!("{name} · {}",entry["connectionLabel"].as_str().unwrap_or("T3 Code")),"type":"agent","description":null});
            if entry["email"].is_string() {
                item["accountEmail"] = entry["email"].clone();
            }
            items.push(item);
        }
        json!(items)
    }

    fn adopt(&mut self, mut registration: Value, credentials: Value) -> Result<()> {
        let client = registered(&registration)?.to_owned();
        ensure!(
            credentials["clientId"] == client && credentials["subject"] == registration["subject"],
            "Mismatched credentials"
        );
        ensure!(
            self.registrations.iter().all(|v| v["clientId"] != client
                || v["subject"].is_null()
                || v["subject"] == registration["subject"]),
            "Connection belongs to another account"
        );
        self.registrations.retain(|v| v["clientId"] != client);
        self.sessions.retain(|v| v["clientId"] != client);
        ensure!(self.registrations.len() < 30, "Too many linked profiles");
        registration
            .as_object_mut()
            .context("Invalid registration")?
            .remove("idTokenHint");
        self.registrations.insert(0, registration);
        self.sessions.insert(0, credentials);
        self.active = Some(client);
        Ok(())
    }
}

pub(crate) fn methods(host: &Host, instance: &str) -> Result<Value> {
    Ok(Profiles::load(host, instance)?.methods())
}
pub(crate) fn reconnect(host: &Host, instance: &str, input: &Value) -> Result<Value> {
    Profiles::load(host, instance)?.reconnect(required(input, "methodId")?)
}

async fn lock(host: &Host, instance: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let mutex = host
        .setup
        .chatgpt_locks
        .lock()
        .map_err(|_| anyhow::anyhow!("Connection store unavailable"))?
        .entry(instance.to_owned())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone();
    Ok(mutex.lock_owned().await)
}

pub(crate) fn status(host: &Host, instance: &str) -> Result<Value> {
    let data = Profiles::load(host, instance)?;
    let Some(credentials) = data.active() else {
        return Ok(json!({"status":"unauthenticated"}));
    };
    let mut result = json!({"status":"authenticated","canLogout":true,"type":"chatgpt","subscriptionSharing":true,
        "profileId":credentials["clientId"]});
    if credentials["email"].is_string() {
        result["email"] = credentials["email"].clone();
    }
    Ok(result)
}

async fn validate_transfer(input: &Value) -> Result<Value> {
    let creds = &input["credentials"];
    let reg = &input["registration"];
    let client = registered(reg)?;
    ensure!(
        creds["clientId"] == client
            && creds["issuer"] == oidc::ISSUER
            && creds["expiresAt"]
                .as_i64()
                .is_some_and(|t| t > oidc::now_ms())
            && creds["scopes"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v == oidc::SHARING)),
        "Invalid or expired connection"
    );
    for field in ["accessToken", "refreshToken", "idToken"] {
        if field == "refreshToken" && creds[field].is_null() {
            continue;
        }
        ensure!(
            required(creds, field)?.len() <= 16384,
            "Token exceeds limit"
        );
    }
    ensure!(input.to_string().len() <= 96 * 1024, "Profile too large");
    let identity = Provider::open()
        .await?
        .verify(required(creds, "idToken")?, client, None)
        .await?;
    ensure!(
        identity["sub"] == creds["subject"]
            && reg["subject"] == identity["sub"]
            && creds["email"] == identity["email"]
            && (reg.get("email").is_none() || reg["email"] == identity["email"]),
        "Profile does not match signed identity"
    );
    Ok(input.clone())
}

pub(super) async fn run(job: &mut Job, host: &Host) -> Result<Value> {
    let instance = job.instance.clone();
    match job.method.as_str() {
        "logout" => {
            let _guard = lock(host, &instance).await?;
            let mut profiles = Profiles::load(host, &instance)?;
            let previous = profiles.active().cloned();
            if let Some(key) = profiles.active.take() {
                profiles.sessions.retain(|s| s["clientId"] != key);
            }
            profiles.save(host, &instance)?;
            if let Some(credential) = previous
                && credential["refreshToken"].is_string()
            {
                let result = async { Provider::open().await?.revoke(&credential).await }.await;
                if result.is_err() {
                    job.notice = Some(
                        "Signed out locally. Confirm disconnection in ChatGPT settings.".into(),
                    );
                }
            }
        }
        method if method.starts_with("remove:") => {
            let _guard = lock(host, &instance).await?;
            let mut profiles = Profiles::load(host, &instance)?;
            let key = method.strip_prefix("remove:").unwrap_or_default();
            let index = profiles
                .registrations
                .iter()
                .position(|v| v["clientId"] == key && profiles.can_remove(v))
                .context("Only incomplete registrations may be removed")?;
            profiles.registrations.remove(index);
            profiles.save(host, &instance)?;
        }
        _ => {
            let verified = if job.method == "import" {
                job.verifying(host)?;
                validate_transfer(&job.transfer).await?
            } else {
                let saved = Profiles::load(host, &instance)?.reconnect(&job.method)?;
                let mut flow =
                    flow::Flow::begin(&host.database.environment, &saved, job.local, &job.op)
                        .await?;
                job.wait(host, flow.interaction.clone())?;
                let returned = flow.callback(&mut job.receive).await?;
                job.verifying(host)?;
                flow.exchange(&returned).await?
            };
            let _guard = lock(host, &instance).await?;
            ensure!(!job.stop.is_cancelled(), "Login cancelled");
            let mut profiles = Profiles::load(host, &instance)?;
            profiles.adopt(
                verified["registration"].clone(),
                verified["credentials"].clone(),
            )?;
            profiles.save(host, &instance)?;
        }
    }
    status(host, &instance)
}

pub(crate) async fn handoff(input: &Value, stream: &crate::rpc::Stream) -> Result<Value> {
    let instance = required(input, "instanceId")?;
    let environment = required(input, "environmentId")?;
    let op = required(input, "attemptId")?;
    ensure!(
        op.len() <= 128
            && instance.len() <= 64
            && environment.len() <= 128
            && input.to_string().len() < 65536,
        "Invalid sign-in request"
    );
    let mut state = super::initial(instance, "codex");
    state["credentialOwner"] = json!("t3");
    state["flowId"] = json!(op);
    state["phase"] = json!("starting");
    state["methods"] = json!([]);
    state["expiresAt"] = json!(timestamp(
        time::OffsetDateTime::now_utc() + time::Duration::minutes(15)
    ));
    stream.one(json!({"phase":"auth","state":state})).await?;
    let work = async {
        let mut flow = flow::Flow::begin(environment, &input["profile"], true, op).await?;
        state["phase"] = json!("waiting");
        state["authorizationUrl"] = flow.interaction["url"].clone();
        state["interaction"] = flow.interaction.clone();
        state["interaction"]["acceptsCallback"] = json!(false);
        stream.one(json!({"phase":"auth","state":state})).await?;
        let (_hold, mut rx) = mpsc::channel(1);
        let answer = flow.callback(&mut rx).await?;
        clear(&mut state, "verifying");
        stream.one(json!({"phase":"auth","state":state})).await?;
        let transferred = flow.exchange(&answer).await?;
        stream
            .one(json!({"phase":"finished","profile":transferred}))
            .await?;
        Ok::<_, anyhow::Error>(Value::Null)
    };
    tokio::time::timeout(Duration::from_secs(900), work)
        .await
        .ok()
        .and_then(Result::ok)
        .context("Could not finish the ChatGPT connection")
}
