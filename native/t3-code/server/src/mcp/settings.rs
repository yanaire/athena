//! Validate configurations at the write boundary. Stored settings contain
//! only placeholders. Values are unsealed for the selected server at use.
use super::*;
use crate::{auth::Session, digest, vault};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

pub fn permission(input: &Value, session: &Session) -> &'static str {
    let patch = &input["patch"];
    let projects = patch["projectSettingsOverrides"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values());
    let management = input["providerInstanceMutation"].is_object()
        || [
            "providers",
            "providerInstances",
            "usageLimitSources",
            "textGenerators",
            "secretProviders",
            "mcpServers",
        ]
        .iter()
        .any(|k| patch.get(*k).is_some())
        || projects
            .clone()
            .any(|p| entries(p, "mcpServers").any(|(_, s)| s.get("transport").is_some()));
    let terminal = [
        "workflowsEnabled",
        "defaultProjectScripts",
        "projectScriptOverrides",
    ]
    .iter()
    .any(|k| patch.get(*k).is_some())
        || projects
            .clone()
            .any(|p| p.get("defaultProjectScripts").is_some());
    let access = [
        "requireConnectDeviceApproval",
        "enablePreviewTunnel",
        "linkedEnvironmentsEnabled",
    ]
    .iter()
    .any(|k| patch.get(*k).is_some());
    let settings = patch.as_object().is_none_or(|m| {
        m.keys().any(|k| {
            !matches!(
                k.as_str(),
                "providers"
                    | "providerInstances"
                    | "usageLimitSources"
                    | "textGenerators"
                    | "secretProviders"
                    | "mcpServers"
                    | "requireConnectDeviceApproval"
                    | "enablePreviewTunnel"
                    | "linkedEnvironmentsEnabled"
            )
        })
    });
    if management && !session.permits("providers:manage") {
        return "provider.auth.start";
    }
    if terminal && !session.permits("terminal:operate") {
        return "workflows.saveDefinition";
    }
    if access && !session.permits("access:write") {
        return "guestShare.create";
    }
    if settings || !management && !access {
        "server.updateSettings"
    } else if management {
        "provider.auth.start"
    } else {
        "guestShare.create"
    }
}
pub fn merge(current: &mut Value, patch: &Value) -> Result<()> {
    if !current.is_object() {
        *current = json!({});
    }
    let map = current.as_object_mut().unwrap();
    for (name, value) in patch.as_object().context("Expected settings map")? {
        ensure!(
            !name.trim().is_empty() && name.len() <= 512 && !name.contains('\0'),
            "Invalid settings key"
        );
        if value.is_null() {
            map.remove(name);
        } else {
            ensure!(value.is_object(), "Invalid server or project setting");
            map.insert(name.clone(), value.clone());
        }
    }
    Ok(())
}
pub fn name_valid(name: &str) -> bool {
    name.len() <= 48
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c))
        && !matches!(name, "t3-code" | "t3-code-direct")
}
fn valid_switches(v: &Value, field: &str) -> Result<()> {
    let Some(value) = v.get(field) else {
        return Ok(());
    };
    ensure!(
        value.as_object().is_some_and(|m| m.len() <= 8192
            && m.iter()
                .all(|(k, v)| !k.trim().is_empty() && k.len() <= 256 && v.is_boolean())),
        "Invalid {field} switches"
    );
    Ok(())
}
pub fn switches(v: &Value) -> Result<Value> {
    let mut result = json!({});
    for k in ["skills", "mcpServers"] {
        valid_switches(v, k)?;
        if v[k].is_object() {
            result[k] = v[k].clone();
        }
    }
    ensure!(v.is_object(), "Expected tool overrides");
    Ok(result)
}

fn slot(owner: Option<&str>, server: &str, kind: &str, name: &str) -> String {
    let name = if kind == "headers" {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    };
    format!(
        "mcp-value:{}",
        digest(json!([owner, server, kind, name]).to_string())
    )
}
fn variables(
    transport: &mut Value,
    mut visit: impl FnMut(&str, &str, &mut Value) -> Result<()>,
) -> Result<()> {
    let kind = match required(transport, "type")? {
        "stdio" => {
            ensure!(
                !required(transport, "command")?
                    .trim_start()
                    .starts_with('-'),
                "Invalid MCP server command"
            );
            if !transport["args"].is_array() {
                ensure!(transport["args"].is_null(), "Invalid server arguments");
                transport["args"] = json!([]);
            }
            ensure!(
                rows(transport, "args").len() <= 256
                    && rows(transport, "args").iter().all(|v| v
                        .as_str()
                        .is_some_and(|s| s.len() < 65_536 && !s.contains('\0'))),
                "Invalid server arguments"
            );
            ensure!(
                transport.get("headers").is_none() && transport.get("oauth").is_none(),
                "Unexpected HTTP options"
            );
            "env"
        }
        "http" => {
            let url = required(transport, "url")?;
            ensure!(
                url.len() <= 8192 && !url.chars().any(char::is_control),
                "Invalid MCP URL"
            );
            if !url.contains("\x24{") {
                address(url)?;
            }
            ensure!(
                transport.get("env").is_none() && transport.get("command").is_none(),
                "Unexpected process options"
            );
            if let Some(oauth) = transport.get_mut("oauth") {
                required(oauth, "clientId")?;
                for k in ["issuer", "tokenEndpoint"] {
                    if let Some(addr) = oauth[k].as_str() {
                        address(addr)?;
                    }
                }
                if let Some(secret) = oauth.get_mut("clientSecret") {
                    ensure!(secret.is_object(), "Expected secret");
                    secret["sensitive"] = json!(true);
                    visit("oauth", "clientSecret", secret)?;
                }
            }
            "headers"
        }
        _ => bail!("Unknown MCP transport"),
    };
    if transport.get(kind).is_none() {
        transport[kind] = json!([]);
    }
    let variables = transport[kind]
        .as_array_mut()
        .context("Invalid server variables")?;
    ensure!(variables.len() <= 256, "Too many variables");
    let mut seen = HashSet::new();
    for v in variables {
        let key = required(v, "name")?.to_owned();
        let canonical = if kind == "env" {
            ensure!(
                key.len() <= 256
                    && key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
                "Invalid environment variable name"
            );
            key.clone()
        } else {
            let name = key.to_ascii_lowercase();
            ensure!(
                key.len() <= 256
                    && reqwest::header::HeaderName::from_bytes(key.as_bytes()).is_ok()
                    && !matches!(
                        name.as_str(),
                        "host"
                            | "connection"
                            | "content-length"
                            | "transfer-encoding"
                            | "proxy-authorization"
                            | "upgrade"
                            | "mcp-session-id"
                    ),
                "Invalid MCP header"
            );
            if matches!(
                name.as_str(),
                "authorization" | "cookie" | "x-api-key" | "api-key"
            ) {
                v["sensitive"] = json!(true);
            }
            name
        };
        ensure!(seen.insert(canonical), "Duplicate {kind} entry");
        visit(kind, &key, v)?;
    }
    Ok(())
}
pub(crate) fn address(text: &str) -> Result<url::Url> {
    let url = url::Url::parse(text).map_err(|_| anyhow!("Invalid MCP URL"))?;
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain("localhost")) => true,
        _ => false,
    };
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && (url.scheme() == "https" || local && url.scheme() == "http"),
        "Use HTTPS or a loopback HTTP endpoint without credentials or a fragment"
    );
    Ok(url)
}
fn visit_all(
    settings: &mut Value,
    mut visit: impl FnMut(Option<&str>, &str, &str, &str, &mut Value) -> Result<()>,
) -> Result<()> {
    let mut visit_owner = |owner: Option<&str>, scope: &mut Value| -> Result<()> {
        if owner.is_some() {
            valid_switches(scope, "disabledSkills")?;
        } else if let Some(values) = scope.get("disabledSkills") {
            ensure!(
                values.as_array().is_some_and(|a| a.len() <= 8192
                    && a.iter().all(|v| v
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256))),
                "Invalid disabled skills"
            );
        }
        let Some(servers) = scope.get_mut("mcpServers") else {
            return Ok(());
        };
        let servers = servers.as_object_mut().context("Invalid servers")?;
        ensure!(servers.len() <= 256, "Too many servers");
        for (name, server) in servers {
            ensure!(
                name_valid(name) && server.is_object(),
                "Invalid or reserved MCP server name"
            );
            if server.get("enabled").is_none() {
                server["enabled"] = json!(true);
            }
            ensure!(server["enabled"].is_boolean(), "Expected server switch");
            if let Some(t) = server.get_mut("transport") {
                variables(t, |kind, key, v| visit(owner, name, kind, key, v))?;
            } else {
                ensure!(owner.is_some(), "Server transport missing");
            }
        }
        Ok(())
    };
    visit_owner(None, settings)?;
    for (id, scope) in settings
        .get_mut("projectSettingsOverrides")
        .and_then(Value::as_object_mut)
        .into_iter()
        .flatten()
    {
        visit_owner(Some(id), scope)?;
    }
    Ok(())
}
pub(crate) fn protect(
    host: &Host,
    db: &Connection,
    before: &Value,
    after: &mut Value,
    caller_project: Option<&str>,
) -> Result<()> {
    let mut old = HashMap::new();
    visit_all(&mut before.clone(), |owner, server, kind, name, v| {
        if flag(v, "valueRedacted") {
            old.insert(slot(owner, server, kind, name), v.clone());
        }
        Ok(())
    })?;
    let mut keep = HashSet::new();
    let mut writes = Vec::new();
    visit_all(after, |owner, server, kind, name, v| {
        let id = slot(owner, server, kind, name);
        let sensitive = flag(v, "sensitive");
        let mut value = s(v, "value").to_owned();
        if let Some(reference) = v["secretRef"].as_str() {
            let pid = caller_project.context("References require a calling project")?;
            ensure!(
                sensitive && owner.is_none_or(|owner| owner == pid),
                "Secret reference cannot cross projects"
            );
            let secret = crate::secrets::consume(host, db, reference, pid)?;
            value = format!("{}{secret}", s(v, "prefix"));
        }
        ensure!(
            value.len() <= 128 * 1024
                && !value.contains('\0')
                && (kind != "headers" || !value.contains(['\r', '\n'])),
            "Invalid server variable"
        );
        let mut redacted = false;
        if sensitive && !value.is_empty() {
            writes.push((id.clone(), std::mem::take(&mut value)));
            redacted = true;
        } else if sensitive && flag(v, "valueRedacted") {
            let from = &v["storedAs"];
            let previous = slot(
                owner,
                from["server"].as_str().unwrap_or(server),
                kind,
                from["variable"].as_str().unwrap_or(name),
            );
            ensure!(
                old.contains_key(&previous),
                "Cannot restore an unknown secret"
            );
            if previous != id {
                writes.push((
                    id.clone(),
                    vault::get(host, db, &previous)?.context("Missing saved value")?,
                ));
            }
            redacted = true;
        }
        *v = json!({"value":value,"sensitive":sensitive});
        if kind != "oauth" {
            v["name"] = json!(name);
        }
        if redacted {
            keep.insert(id);
            v["valueRedacted"] = json!(true);
        }
        Ok(())
    })?;
    for key in old.keys().filter(|k| !keep.contains(*k)) {
        vault::remove(db, key)?;
    }
    for (key, value) in writes {
        vault::set(host, db, &key, &value)?;
    }
    Ok(())
}
pub(super) fn unseal(
    host: &Host,
    db: &Connection,
    owner: Option<&str>,
    name: &str,
    t: &mut Value,
) -> Result<()> {
    variables(t, |kind, key, v| {
        if flag(v, "valueRedacted") {
            v["value"] = json!(
                vault::get(host, db, &slot(owner, name, kind, key))?
                    .context("Missing MCP credential")?
            );
            v.as_object_mut().unwrap().remove("valueRedacted");
        }
        Ok(())
    })
}
