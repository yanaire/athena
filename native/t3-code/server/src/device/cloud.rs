//! Credentials live in the server vault. Only the server contacts a gateway.
//! A saved token is never forwarded to a host being edited.
use super::*;
use crate::{db::records, vault};
use reqwest::{Client, RequestBuilder};
use rusqlite::Connection;
use std::env;
mod expo;
mod lease;
mod simlock;
pub(crate) use lease::{Leases, service};
pub(super) use lease::{
    action, launch_args, screenshot, send_input, start, stop, stop_all, upstream,
};
const HIDDEN: &str = "••••••";
const GROUP: &str = "device.leases";

fn slot(key: &str) -> String {
    format!("device:{}", crate::digest(key))
}
fn endpoint(raw: &str) -> Result<url::Url> {
    ensure!(
        raw.len() < 2048 && !raw.chars().any(char::is_control),
        "Invalid device endpoint"
    );
    let url = crate::mcp::settings::address(raw)?;
    ensure!(url.query().is_none(), "Invalid device endpoint");
    Ok(url)
}
fn origin(raw: &str) -> Result<String> {
    let url = endpoint(raw)?;
    ensure!(url.path() == "/", "Enter the gateway origin without a path");
    Ok(url.origin().ascii_serialization())
}
pub(super) fn validate(config: &Value) -> Result<()> {
    let key = required(config, "id")?;
    ensure!(
        key != "local" && machine::identifier(key) && key.trim() == key,
        "Invalid device host ID"
    );
    ensure!(
        required(config, "label")?.len() <= 256,
        "Invalid host label"
    );
    let range = |name: &str, d: u64, max: u64| -> Result<u64> {
        let v = config
            .get(name)
            .map_or(Some(d), Value::as_u64)
            .context("Invalid session limit")?;
        ensure!((1..=max).contains(&v), "Invalid session limit");
        Ok(v)
    };
    match s(config, "kind") {
        "ssh" => {
            if !config["port"].is_null() {
                range("port", 22, 65535)?;
            }
            machine::ssh(config)?;
        }
        "eas" => {
            ensure!(
                range("idleMinutes", 10, 60)? < range("maxSessionMinutes", 30, 115)?,
                "Idle time must be shorter than the Expo session"
            );
            range("maxConcurrentSessions", 2, 20)?;
        }
        "simlock" => {
            origin(required(config, "gatewayUrl")?)?;
            range("maxLeases", 2, 20)?;
            ensure!(
                range("maxLeaseMinutes", 60, 240)? >= 5,
                "A Simlock lease must last at least 5 minutes"
            );
        }
        _ => bail!("Invalid device host kind"),
    }
    Ok(())
}
pub(crate) fn protect(
    host: &Host,
    db: &Connection,
    before: &Value,
    settings: &mut Value,
) -> Result<()> {
    let mut seen = HashSet::new();
    let active = records::list(db, GROUP)?;
    for (key, kind, field) in [
        ("deviceHosts", "ssh", ""),
        ("easDeviceHosts", "eas", "accessToken"),
        ("simlockDeviceHosts", "simlock", "agentToken"),
    ] {
        if settings.get(key).is_some() {
            let hosts = settings[key]
                .as_array_mut()
                .context("Expected a list of device hosts")?;
            ensure!(hosts.len() <= 32, "Too many device hosts");
            for config in hosts {
                ensure!(
                    config.is_object() && (config["kind"].is_null() || config["kind"] == kind),
                    "Invalid device host"
                );
                config["kind"] = json!(kind);
                validate(config)?;
                let id = required(config, "id")?.to_string();
                ensure!(seen.insert(id.clone()), "Duplicate device host");
                if field.is_empty() {
                    continue;
                }
                let old = rows(before, key)
                    .iter()
                    .find(|v| v["id"] == id)
                    .unwrap_or(&Value::Null);
                let name = slot(&id);
                let is_active = active.iter().any(|v| v["hostId"] == id);
                ensure!(
                    !is_active || old == config,
                    "Stop active cloud sessions before editing this host"
                );
                match config.get(field) {
                    Some(Value::String(v)) if v == HIDDEN => {
                        ensure!(
                            old[field] == HIDDEN && old["gatewayUrl"] == config["gatewayUrl"],
                            "Provide a new token for the changed gateway"
                        );
                    }
                    Some(Value::String(v)) if !v.trim().is_empty() => {
                        check_token(v)?;
                        vault::set(host, db, &name, v.trim())?;
                        config[field] = json!(HIDDEN);
                    }
                    Some(v @ Value::Object(_)) => {
                        required(v, "provider")?;
                        required(v, "reference")?;
                        vault::remove(db, &name)?;
                    }
                    None | Some(Value::Null | Value::String(_)) => {
                        vault::remove(db, &name)?;
                        config[field] = json!("");
                    }
                    _ => bail!("Invalid device credential"),
                }
            }
        }
    }
    for key in ["easDeviceHosts", "simlockDeviceHosts"] {
        for row in rows(before, key) {
            let id = s(row, "id");
            if !rows(settings, key).iter().any(|cfg| cfg["id"] == id) {
                ensure!(
                    !active.iter().any(|v| v["hostId"] == id),
                    "Stop active cloud sessions before removing this host"
                );
                if !["easDeviceHosts", "simlockDeviceHosts"]
                    .iter()
                    .any(|k| rows(settings, k).iter().any(|v| v["id"] == id))
                {
                    vault::remove(db, &slot(id))?;
                }
            }
        }
    }
    Ok(())
}

fn check_token(v: &str) -> Result<()> {
    ensure!(
        !v.trim().is_empty() && v.len() <= 32_768 && !v.chars().any(char::is_control),
        "Invalid device credential"
    );
    Ok(())
}
async fn credential(host: &Shared, cfg: &Value, key: &str) -> Result<Option<String>> {
    let secret = match &cfg[key] {
        Value::Object(_) => {
            let source = cfg[key].clone();
            let host = host.clone();
            tokio::task::spawn_blocking(move || crate::secrets::source::resolve(&host, &source))
                .await??
        }
        Value::String(v) if v == HIDDEN => {
            let id = required(cfg, "id")?;
            host.database.read(|db| {
                let set = crate::db::Database::settings_from(db)?;
                let list = if key == "accessToken" {
                    "easDeviceHosts"
                } else {
                    "simlockDeviceHosts"
                };
                ensure!(
                    rows(&set, list).iter().any(|old| old["id"] == id
                        && old["gatewayUrl"] == cfg["gatewayUrl"]
                        && old[key] == HIDDEN),
                    "Device host changed"
                );
                vault::get(host, db, &slot(id))?.context("Saved device credential is unavailable")
            })?
        }
        Value::String(v) if !v.is_empty() => v.clone(),
        _ => return Ok(None),
    };
    check_token(&secret)?;
    Ok(Some(secret.trim().into()))
}
fn client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(18))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}
async fn response(request: RequestBuilder) -> Result<Value> {
    use futures_util::StreamExt;
    let res = request
        .send()
        .await
        .map_err(|_| anyhow!("Device service unreachable"))?;
    let code = res.status();
    ensure!(
        code.is_success(),
        "Device service returned HTTP {}",
        code.as_u16()
    );
    let mut body = res.bytes_stream();
    let mut bytes = vec![];
    while let Some(chunk) = body.next().await {
        let data = chunk.map_err(|_| anyhow!("Device service disconnected"))?;
        ensure!(
            bytes.len() + data.len() <= 8 * 1024 * 1024,
            "Device response too large"
        );
        bytes.extend_from_slice(&data);
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("Invalid device service response"))
}
pub(super) async fn identity(
    host: &Shared,
    settings: &Value,
    method: &str,
    input: &Value,
) -> Result<Value> {
    let eas = method == "device.easAccount";
    let (list, key) = if eas {
        ("easDeviceHosts", "accessToken")
    } else {
        ("simlockDeviceHosts", "agentToken")
    };
    let mut cfg = rows(settings, list)
        .iter()
        .find(|row| row["id"] == input["hostId"])
        .cloned()
        .unwrap_or_else(|| json!({}));
    let entered = input[key].is_object() || !s(input, key).is_empty() && input[key] != HIDDEN;
    if let Some(raw) = input["gatewayUrl"].as_str() {
        let gateway = origin(raw)?;
        if origin(s(&cfg, "gatewayUrl")).ok().as_deref() != Some(&gateway) {
            cfg[key] = Value::Null;
        }
        cfg["gatewayUrl"] = json!(gateway);
    }
    if entered {
        cfg[key] = input[key].clone();
    }
    if eas {
        expo::account(host, &cfg).await
    } else {
        simlock::identity(host, &cfg, entered).await
    }
}
pub(super) async fn scan(host: &Shared, cfg: &Value, inspect: bool) -> Result<Scan> {
    validate(cfg)?;
    let eas = cfg["kind"] == "eas";
    let mut available = if inspect {
        vec![]
    } else if eas {
        expo::catalog(host, cfg).await?
    } else {
        simlock::catalog(host, cfg).await?
    };
    available.extend(host.devices.leases.running(s(cfg, "id")));
    let mut info = summary(
        cfg,
        eas || available.iter().any(|d| d["platform"] == "ios"),
        eas || available.iter().any(|d| d["platform"] == "android"),
    );
    info["hubInstalled"] = json!(true);
    info["agentDeviceInstalled"] =
        json!(tools::agent(&machine::Machine::new(host, &local())?).is_some());
    Ok(Scan {
        summary: info,
        devices: available,
        status: json!({"status":"ready"}),
    })
}
