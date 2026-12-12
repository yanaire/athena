//! Connect has a separate trust boundary from development loopback APIs.
use crate::{Host, Shared, process, required, rpc::Stream};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};
mod client;
mod proof;
pub(crate) use proof::delivery;
mod activity;
mod enrollment;
#[cfg(test)]
mod guest_stream_tests;
mod http;
mod login;
mod runtime;
pub(crate) use client::{relay_failure, relay_request};
pub(crate) use http::{request, routes};
pub(crate) use runtime::service;
fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}
#[derive(Default)]
pub(crate) struct Connect {
    login: login::Login,
    progress: tokio::sync::watch::Sender<Value>,
    facts: tokio::sync::watch::Sender<Value>,
    reachable: tokio::sync::watch::Sender<Value>,
    wake: tokio::sync::Notify,
    inbox: tokio::sync::Notify,
    activity: tokio::sync::Notify,
    trust: std::sync::Mutex<()>,
    guard: tokio::sync::Mutex<()>,
    task: tokio::sync::Mutex<Option<runtime::Connector>>,
}
impl Connect {
    pub fn progress(&self) -> tokio::sync::watch::Receiver<Value> {
        self.progress.subscribe()
    }
}

use crate::{auth, db::records, vault};
const CREDENTIAL: &str = "connect:relay";
const STATE: &str = "connect";
const OPTIONS: &str = "preferences";

/// A policy change takes effect when the profile is next opened. Forget the
/// local link, connector, pending enrollment and auto-resume intent before
/// starting workers, without calling the network or signing the user out.
pub(crate) fn enforce_policy(host: &Host) -> Result<()> {
    if !crate::policy::allowed("connect") {
        host.database.edit_records(|db| {
            clear_link(db)?;
            records::delete(db, STATE, enrollment::KEY)?;
            Ok(())
        })?;
        host.connect
            .facts
            .send_replace(json!({"status":"disabled"}));
    }
    Ok(())
}

fn clear_link(db: &rusqlite::Connection) -> Result<()> {
    vault::remove(db, CREDENTIAL)?;
    records::delete(db, STATE, OPTIONS)?;
    records::delete(db, STATE, "desired")?;
    Ok(())
}

impl Connect {
    pub(crate) fn hostname(&self) -> Option<String> {
        let facts = self.facts.borrow();
        if facts["readyConnections"].as_u64().unwrap_or_default() == 0 {
            return None;
        }
        facts["hostname"].as_str().map(str::to_string)
    }
    pub(crate) fn facts(&self) -> tokio::sync::watch::Receiver<Value> {
        self.facts.subscribe()
    }
    pub(crate) fn current(&self) -> Value {
        self.facts.borrow().clone()
    }
}
fn config(host: &Host) -> Result<Value> {
    host.database.read(|db| {
        let Some(value) = vault::get(host, db, CREDENTIAL)? else {
            return Ok(Value::Null);
        };
        Ok(serde_json::from_str(&value)?)
    })
}
fn link_status(host: &Host, local: bool) -> Result<Value> {
    let cfg = config(host)?;
    let prefs = host.database.record(STATE, OPTIONS)?.unwrap_or_default();
    let active = host.connect.hostname();
    let mut reply = json!({"linked":cfg["cloudUserId"].is_string(),"cloudUserId":cfg["cloudUserId"],"relayUrl":cfg["relayUrl"],
        "relayIssuer":cfg["relayIssuer"],"managedTunnelActive":cfg["endpointRuntime"].is_object(),
        "publishAgentActivity":prefs["publishAgentActivity"]==true,"holdWebhooksWhileOffline":prefs["holdWebhooksWhileOffline"]==true,
        "linkRevoked":cfg["revoked"]==true,"linkableHere":local && crate::policy::allowed("connect")});
    if let Some(host) = active {
        reply["tunnelHostname"] = json!(host);
    }
    if host.connect.reachable.borrow().is_object() {
        reply["reachability"] = host.connect.reachable.borrow().clone();
    }
    Ok(reply)
}
fn validate(input: &Value) -> Result<Value> {
    let mut result = json!({});
    for name in [
        "relayUrl",
        "cloudUserId",
        "environmentCredential",
        "cloudMintPublicKey",
    ] {
        let value = required(input, name)?;
        ensure!(
            value.len() <= 32 * 1024 && !value.contains('\0'),
            "Invalid relay configuration"
        );
        result[name] = json!(value.trim());
    }
    let relay = s(&result, "relayUrl").trim_end_matches('/').to_owned();
    let parsed = crate::mcp::settings::address(&relay)?;
    ensure!(
        parsed.query().is_none() && relay.len() <= 2048,
        "Invalid relay URL"
    );
    result["relayUrl"] = json!(relay);
    let issuer = input["relayIssuer"]
        .as_str()
        .unwrap_or(&relay)
        .trim()
        .trim_end_matches('/');
    ensure!(
        !issuer.is_empty() && issuer.len() <= 2048 && !issuer.chars().any(char::is_control),
        "Invalid relay issuer"
    );
    result["relayIssuer"] = json!(issuer);
    proof::public(s(&result, "cloudMintPublicKey"))?;
    ensure!(
        !s(&result, "environmentCredential")
            .chars()
            .any(char::is_control)
            && !s(&result, "cloudUserId").chars().any(char::is_control),
        "Invalid relay credential"
    );
    result["endpointRuntime"] = Value::Null;
    if !input["endpointRuntime"].is_null() {
        let data = &input["endpointRuntime"];
        ensure!(
            data["providerKind"] == "cloudflare_tunnel",
            "Unsupported tunnel"
        );
        let token = required(data, "connectorToken")?;
        ensure!(
            token.len() <= 48 * 1024 && !token.chars().any(char::is_control),
            "Invalid tunnel credential"
        );
        result["endpointRuntime"] =
            json!({"providerKind":"cloudflare_tunnel","connectorToken":token});
        for key in ["tunnelId", "tunnelName"] {
            if !data[key].is_null() {
                let v = required(data, key)?;
                ensure!(
                    v.len() <= 512 && !v.chars().any(char::is_control),
                    "Invalid tunnel ID"
                );
                result["endpointRuntime"][key] = json!(v);
            }
        }
    }
    Ok(result)
}
fn save(host: &Host, cfg: &Value) -> Result<()> {
    host.database.edit_records(|db| {
        if cfg.is_null() {
            clear_link(db)?;
        } else {
            vault::set(host, db, CREDENTIAL, &cfg.to_string())?;
        }
        Ok(())
    })?;
    host.connect.reachable.send_replace(Value::Null);
    host.connect.activity.notify_one();
    Ok(())
}
async fn body(response: reqwest::Response) -> Result<Value> {
    let code = response.status();
    if matches!(code.as_u16(), 401 | 403) {
        bail!("Relay authorization rejected");
    }
    ensure!(code.is_success(), "Relay returned HTTP {}", code.as_u16());
    parse_body(response, 1024 * 1024).await
}
async fn parse_body(mut response: reqwest::Response, limit: usize) -> Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Relay response interrupted"))?
    {
        ensure!(
            bytes.len() + chunk.len() <= limit,
            "Oversized relay response"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn http_client(seconds: u64) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(seconds))
        .build()?)
}
async fn relay(host: &Host, cfg: &Value, path: &str, payload: Value) -> Result<Value> {
    crate::policy::require("connect")?;
    let mut url = format!(
        "{}/v1/environments/{}/",
        required(cfg, "relayUrl")?,
        host.database.environment
    );
    url.push_str(path);
    let client = http_client(if path == "tunnel" { 120 } else { 15 })?;
    let request = client
        .post(url)
        .bearer_auth(required(cfg, "environmentCredential")?);
    let request = if payload.is_null() {
        request
    } else {
        request.json(&payload)
    };
    let res = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Relay unreachable"))?;
    body(res).await
}
async fn apply(host: &Shared, input: &Value) -> Result<Value> {
    let old = config(host)?;
    let mut next = validate(input)?;
    ensure!(
        old.is_null() || old["cloudUserId"] == next["cloudUserId"],
        "Unlink the existing relay account first"
    );
    if next["endpointRuntime"].is_object() {
        let client = client::resolve(host, false).await?;
        ensure!(
            client["status"] == "available",
            "Install a compatible relay client first"
        );
        runtime::register(host, &mut next).await?;
    }
    runtime::stop(host).await;
    {
        let _trust = host.connect.trust.lock().unwrap_or_else(|e| e.into_inner());
        if !old.is_null()
            && (old["relayIssuer"] != next["relayIssuer"]
                || old["cloudMintPublicKey"] != next["cloudMintPublicKey"])
        {
            host.auth.revoke_connect(host)?;
        }
        save(host, &next)?;
    }
    let runtime = if next["endpointRuntime"].is_object() {
        runtime::start(host, &next).await?
    } else {
        json!({"status":"disabled"})
    };
    Ok(json!({"ok":true,"endpointRuntimeStatus":runtime}))
}
async fn unlink(host: &Shared) -> Result<Value> {
    runtime::stop(host).await;
    {
        let _trust = host.connect.trust.lock().unwrap_or_else(|e| e.into_inner());
        host.auth.revoke_connect(host)?;
        save(host, &Value::Null)?;
    }
    enrollment::clear(host).await?;
    Ok(json!({"ok":true,"endpointRuntimeStatus":{"status":"disabled"}}))
}
async fn preferences(host: &Host, input: &Value, local: bool) -> Result<Value> {
    let mut prefs = host
        .database
        .record(STATE, OPTIONS)?
        .unwrap_or_else(|| json!({}));
    let held = prefs["holdWebhooksWhileOffline"] == true;
    let published = prefs["publishAgentActivity"] == true;
    prefs["publishAgentActivity"] = json!(
        input["publishAgentActivity"]
            .as_bool()
            .context("Missing relay preference")?
    );
    if let Some(hold) = input["holdWebhooksWhileOffline"].as_bool() {
        let cfg = config(host)?;
        ensure!(cfg.is_object(), "No linked account");
        let reply = relay(
            host,
            &cfg,
            "link-preferences",
            json!({"holdWebhooksWhileOffline":hold}),
        )
        .await?;
        ensure!(
            reply["holdWebhooksWhileOffline"] == hold,
            "Relay preference change declined"
        );
        prefs["holdWebhooksWhileOffline"] = json!(hold);
    }
    host.database.put(STATE, OPTIONS, &prefs)?;
    if !held && prefs["holdWebhooksWhileOffline"] == true && host.connect.hostname().is_some() {
        host.connect.inbox.notify_one();
    }
    if published != (prefs["publishAgentActivity"] == true) {
        host.connect.activity.notify_one();
    }
    link_status(host, local)
}
