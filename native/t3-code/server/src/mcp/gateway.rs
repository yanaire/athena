//! Optional environment-managed OAuth. The provider receives a short-lived
//! loopback route only after the user has signed in to that exact transport.
use super::*;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
mod discovery;
mod oauth;
pub(super) mod relay;
type Cache<T> = Mutex<HashMap<String, (Instant, Option<T>)>>;
#[derive(Default)]
pub(crate) struct Gateway {
    pending: Mutex<HashMap<String, oauth::Attempt>>,
    locks: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    discovery: Cache<Value>,
    icons: Cache<String>,
}
impl Gateway {
    fn lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap();
        if let Some(item) = map.get(key).and_then(Weak::upgrade) {
            return item;
        }
        map.retain(|_, v| v.strong_count() > 0);
        let item = Arc::new(Mutex::new(()));
        map.insert(key.into(), Arc::downgrade(&item));
        item
    }
}
fn fingerprint(t: &Value) -> String {
    crate::digest(t.to_string())
}
fn key(name: &str, t: &Value) -> String {
    format!("oauth:{}", crate::digest(json!([name, t]).to_string()))
}
fn enabled(host: &Host) -> Result<bool> {
    Ok(flag(&host.database.settings()?, "mcpGatewayEnabled"))
}
fn configured(host: &Host, name: &str, allow_off: bool) -> Result<Value> {
    host.database.read(|db| {
        let config = crate::config::providers::stored(db)?;
        let row = &config["mcpServers"][name];
        ensure!(row.is_object(), "Unknown MCP server");
        ensure!(allow_off || row["enabled"] != false, "Server disabled");
        let mut t = row["transport"].clone();
        settings::unseal(host, db, None, name, &mut t)?;
        ensure!(
            injection::expand(&mut t)?,
            "Missing MCP server environment value"
        );
        Ok(t)
    })
}
fn transport(host: &Host, input: &Value, name: &str, allow_off: bool) -> Result<Value> {
    if input["threadId"].is_string() {
        let thread = required(input, "threadId")?;
        let provider = required(input, "providerThreadId")?;
        host.database.read(|db| {
            let p = Projection::load(db, thread)?;
            let row = p.row("providerThreads", provider)?;
            ensure!(
                p.0["thread"]["providerInstanceId"] == row["providerInstanceId"]
                    && p.rows("runs")
                        .iter()
                        .rev()
                        .find(|v| v["providerThreadId"].is_string())
                        .is_some_and(|v| v["providerThreadId"] == provider),
                "This provider session changed"
            );
            Ok(())
        })?;
        host.session_tools(thread)?
            .servers
            .remove(name)
            .context("Server not enabled for this thread")
    } else {
        configured(host, name, allow_off)
    }
}
impl Host {
    fn gateway_list(&self, icons: bool) -> Result<Value> {
        let config = self.database.settings()?;
        let active = flag(&config, "mcpGatewayEnabled");
        let mut rows = Vec::new();
        let mut symbols = json!({});
        for (name, entry) in entries(&config, "mcpServers") {
            let raw = &entry["transport"];
            let expanded = configured(self, name, true).ok();
            let t = expanded.as_ref().unwrap_or(raw);
            let mut row = json!({"name":name,"summary":summary(raw),"signIn":"no-sign-in"});
            if entry["enabled"] == false {
                row["unavailable"] = json!("turned-off");
            } else if !active {
                row["unavailable"] = json!("labs-off");
            } else if t["type"] == "stdio" {
                row["unavailable"] = json!("runs-locally");
            } else if expanded.is_none() || settings::address(s(t, "url")).is_err() {
                row["unavailable"] = json!("insecure-address");
            }
            if t["type"] == "http" && expanded.is_some() {
                let available = row["unavailable"].is_null();
                if icons {
                    if available && let Some(data) = discovery::icon(&self.gateway, t) {
                        symbols[name] = json!(data);
                    }
                    continue;
                }
                row["signIn"] = json!(if oauth::load(self, &key(name, t))?.is_some() {
                    "signed-in"
                } else if !available {
                    "signed-out"
                } else {
                    match discovery::lookup(&self.gateway, t) {
                        Ok(Some(_)) => "signed-out",
                        Ok(None) => "no-sign-in",
                        Err(_) => "unreachable",
                    }
                });
                if let Some((_, Some(icon))) = settings::address(s(t, "url")).ok().and_then(|url| {
                    self.gateway
                        .icons
                        .lock()
                        .unwrap()
                        .get(&url.origin().ascii_serialization())
                        .cloned()
                }) {
                    row["icon"] = json!(icon);
                }
            }
            rows.push(row);
        }
        Ok(if icons {
            json!({"icons":symbols})
        } else {
            json!({"enabled":active,"servers":rows})
        })
    }
    pub(crate) fn gateway_api(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "mcpGateway.servers" => return self.gateway_list(false),
            "mcpGateway.serverIcons" => return self.gateway_list(true),
            _ => {}
        }
        let name = required(input, "server")?;
        let logout = method == "mcpGateway.signOut";
        ensure!(logout || enabled(self)?, "Enable the MCP gateway first");
        let t = transport(self, input, name, logout)?;
        ensure!(
            t["type"] == "http",
            "This command server has no OAuth sign-in"
        );
        let key = key(name, &t);
        let lock = self.gateway.lock(&key);
        let _guard = lock.lock().unwrap();
        match method {
            "mcpGateway.signIn.start" | "provider.mcpSignIn.start" => {
                if method.starts_with("provider.")
                    && let Some(grant) = oauth::load(self, &key)?
                {
                    return Ok(json!({"authorizationUrl":null,"signedInAt":grant["signedInAt"]}));
                }
                oauth::start(self, &key, &t)
            }
            "mcpGateway.signIn.complete" | "provider.mcpSignIn.complete" => {
                oauth::complete(self, &key, &t, input)
            }
            "mcpGateway.signOut" => {
                oauth::remove(self, &key)?;
                Ok(Value::Null)
            }
            _ => bail!("Unknown gateway action"),
        }
    }
}
