//! T3's agent tools. Thread switches can enable a named server but never
//! introduce a transport or credentials through an orchestration command.
use crate::{Host, db::Projection, flag, required};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

pub mod bridge;
mod catalog;
pub(crate) mod discovery;
pub(crate) mod gateway;
mod injection;
pub(crate) mod settings;
pub(crate) mod skills;
pub(crate) use catalog::known_tool;
mod actions;
pub(crate) use actions::{finish_child, stop_tasks};
pub(crate) mod http;
pub(crate) mod remote;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn rows<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn entries<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = (&'a String, &'a Value)> + Clone {
    v[k].as_object().into_iter().flatten()
}
fn toggle(v: &Value, name: &str) -> Option<bool> {
    v.as_object()?
        .iter()
        .find_map(|(n, v)| n.eq_ignore_ascii_case(name).then(|| v.as_bool()).flatten())
}
fn bounded(path: &Path, limit: u64) -> Option<String> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= limit as usize).then_some(text)
}
#[derive(Default, Clone)]
pub(crate) struct SessionTools {
    pub servers: BTreeMap<String, Value>,
    pub disabled: BTreeSet<String>,
    pub browser: bool,
    pub device: bool,
}
struct Resolved<'a> {
    project: Option<&'a str>,
    transport: &'a Value,
    settings_enabled: bool,
    enabled: bool,
}
fn resolve<'a>(
    config: &'a Value,
    project: Option<&'a str>,
    overrides: &Value,
) -> (BTreeMap<&'a str, Resolved<'a>>, BTreeSet<String>) {
    let scope = project
        .map(|key| &config["projectSettingsOverrides"][key])
        .unwrap_or(&Value::Null);
    let mut servers = BTreeMap::new();
    for (owner, value) in [(None, config), (project, scope)] {
        for (name, entry) in entries(value, "mcpServers") {
            let enabled = entry["enabled"] != false;
            let selected = overrides["mcpServers"][name].as_bool().unwrap_or(enabled);
            if let Some(t) = entry.get("transport") {
                servers.insert(
                    name.as_str(),
                    Resolved {
                        project: owner,
                        transport: t,
                        settings_enabled: enabled,
                        enabled: selected,
                    },
                );
            } else if let Some(inherited) = servers.get_mut(name.as_str()) {
                inherited.settings_enabled = enabled;
                inherited.enabled = selected;
            }
        }
    }
    let mut disabled = rows(config, "disabledSkills")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect::<BTreeSet<_>>();
    for (name, state) in entries(scope, "disabledSkills") {
        if *state == true {
            disabled.insert(name.to_lowercase());
        } else {
            disabled.remove(&name.to_lowercase());
        }
    }
    (servers, disabled)
}
fn summary(t: &Value) -> String {
    if t["type"] == "http" {
        s(t, "url").into()
    } else {
        std::iter::once(s(t, "command"))
            .chain(rows(t, "args").iter().filter_map(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Host {
    pub(crate) fn agent_tools(&self, input: &Value) -> Result<Value> {
        let config = self.database.settings()?;
        let (project, cwd, overrides) = if let Some(t) = input["threadId"].as_str() {
            self.database.read(|db| {
                let p = Projection::load(db, t)?;
                let thread = &p.0["thread"];
                Ok((
                    thread["projectId"].clone(),
                    Some(self.thread_cwd(db, &p)?),
                    thread["toolOverrides"].clone(),
                ))
            })?
        } else if let Some(id) = input["projectId"].as_str() {
            (
                json!(id),
                Some(self.project_root(&self.project(id)?)?),
                Value::Null,
            )
        } else {
            (Value::Null, None, Value::Null)
        };
        let (servers, disabled) = resolve(&config, project.as_str(), &overrides);
        let rows=servers.into_iter().map(|(name,server)|json!({"name":name,"summary":summary(server.transport),
            "definedBy":if server.project.is_some(){"project"}else{"settings"},"settingsEnabled":server.settings_enabled,"enabled":server.enabled})).collect::<Vec<_>>();
        Ok(
            json!({"mcpServers":rows,"skills":skills::collect(&self.state,&config,cwd.as_deref(),&disabled,&overrides)}),
        )
    }

    pub(crate) fn session_tools(&self, thread: &str) -> Result<SessionTools> {
        self.database.read(|db| {
            let config = crate::config::providers::stored(db)?;
            let p = Projection::load(db, thread)?;
            let thread = &p.0["thread"];
            let switches = &thread["toolOverrides"];
            let (candidates, mut disabled) =
                resolve(&config, thread["projectId"].as_str(), switches);
            for (name, enabled) in entries(switches, "skills") {
                if *enabled == false {
                    disabled.insert(name.to_lowercase());
                } else {
                    disabled.remove(&name.to_lowercase());
                }
            }
            let mut servers = BTreeMap::new();
            for (name, server) in candidates {
                if !server.enabled {
                    continue;
                }
                let mut t = server.transport.clone();
                settings::unseal(self, db, server.project, name, &mut t)?;
                if injection::expand(&mut t)? {
                    servers.insert(name.to_owned(), t);
                }
            }
            Ok(SessionTools {
                servers,
                disabled,
                device: crate::device::available(&config, thread),
                browser: crate::preview::agent::enabled(&config, thread),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_and_thread_switches_never_create_transports() {
        let config = json!({"mcpServers":{"first":{"transport":{"command":"app"}},"other":{"transport":{"command":"old"}}},
            "disabledSkills":["SKILL"],"projectSettingsOverrides":{"p":{"disabledSkills":{"skill":false,"other":true},
            "mcpServers":{"first":{"enabled":false},"other":{"transport":{"command":"new"}},"stray":{"enabled":true}}}}});
        let (rows, off) = resolve(
            &config,
            Some("p"),
            &json!({"mcpServers":{"first":true,"unknown":true}}),
        );
        assert_eq!(rows.len(), 2);
        assert!(rows["first"].enabled && !rows["first"].settings_enabled);
        assert_eq!(rows["first"].project, None);
        assert_eq!(rows["other"].project, Some("p"));
        assert_eq!(rows["other"].transport["command"], "new");
        assert_eq!(off, BTreeSet::from(["other".to_owned()]));
    }
}
