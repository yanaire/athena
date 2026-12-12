//! Rules cover both driver defaults and per-instance overrides. The original
//! preferences stay on disk; the final profile is checked again at launch.
use super::*;
use crate::config::providers::{built_in, valid_name};
use std::collections::BTreeSet;

const LAUNCH_OVERRIDE: &str = "T3CODE_CODEX_LAUNCH_ARGS";
const PINNABLE: [&str; 2] = ["binaryPath", "launchArgs"];
// The native host also supports legacy aliases absent from the upstream schema.
const RUNTIME_FIELDS: [&str; 8] = [
    "binaryPath",
    "commandPath",
    "commandArgs",
    "args",
    "launchArgs",
    "serverUrl",
    "homePath",
    "shadowHomePath",
];

fn var_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_ascii_uppercase()
    } else {
        name.to_owned()
    }
}
fn pin<'a>(policy: &'a Policy, driver: &str) -> &'a Value {
    &policy.document["limits"]["providers"]["instances"][driver]
}
fn allowed_driver(policy: &Policy, driver: &str) -> bool {
    let limits = &policy.document["limits"];
    let allowed = &limits["providers"]["allowedDrivers"];
    // Arbitrary legacy ACP instances have no launch contract.
    (driver != "acp" || limits["maxRuntimeMode"].is_null())
        && (!allowed.is_array() || items(allowed).any(|item| item == driver))
}
pub(crate) fn driver_allowed(driver: &str) -> bool {
    current().is_ok_and(|policy| allowed_driver(policy, driver))
}
pub(crate) fn check_driver(driver: &str) -> Result<()> {
    let policy = current()?;
    ensure!(
        allowed_driver(policy, driver),
        policy.denied(&format!("the {driver} provider"))
    );
    Ok(())
}
pub(crate) fn check_generators() -> Result<()> {
    let policy = current()?;
    ensure!(
        !policy.document["limits"]["providers"]["allowedDrivers"].is_array(),
        policy.denied("external text generators")
    );
    Ok(())
}

pub(super) fn validate_limits(limits: &Value) -> Result<Option<Value>> {
    let providers = &limits["providers"];
    let recognized = |name: &str| name == "grok" || items(&SCHEMAS["drivers"]).any(|v| v == name);
    let mut summary = json!({});
    if let Some(allowed) = providers.get("allowedDrivers") {
        ensure!(
            items(allowed).all(|name| name.as_str().is_some_and(recognized)),
            "Unknown provider in allowedDrivers"
        );
        summary["allowedDrivers"] = allowed.clone();
    }
    for (driver, rule) in object(&providers["instances"]) {
        ensure!(recognized(driver), "Unknown managed provider");
        if driver == "grok" {
            continue;
        }
        for field in PINNABLE {
            if let Some(value) = rule.get(field) {
                let value = value.as_str().context("Expected a provider setting")?;
                ensure!(
                    items(&SCHEMAS["launchFields"][driver])
                        .any(|f| f == &format!("config.{field}")),
                    "The {driver} provider has no {field} setting"
                );
                ensure!(
                    !value.trim().is_empty() && !value.contains('\0'),
                    "Invalid managed {field}"
                );
                if field == "launchArgs" {
                    tokenize(value)?;
                } else {
                    ensure!(!value.trim().starts_with('-'), "Invalid managed binaryPath");
                }
            }
        }
        let mut names = BTreeSet::new();
        for entry in items(&rule["environment"]) {
            let name = s(entry, "name");
            ensure!(
                valid_name(name) && !s(entry, "value").contains('\0'),
                "Invalid managed environment variable"
            );
            ensure!(
                names.insert(var_key(name)),
                "Repeated managed environment variable"
            );
        }
    }
    let ceiling = limits["maxRuntimeMode"].is_string();
    for (driver, available) in object(&SCHEMAS["launchFields"]) {
        let rule = &providers["instances"][driver];
        let mut fields: Vec<Value> = if ceiling {
            items(available)
                .filter(|f| *f != "environment")
                .cloned()
                .collect()
        } else if rule["locked"] == true {
            PINNABLE
                .into_iter()
                .filter(|f| rule.get(*f).is_some())
                .map(|f| json!(format!("config.{f}")))
                .collect()
        } else {
            continue;
        };
        let mut add = |key: &str| {
            let field = json!(format!("config.{key}"));
            if !fields.contains(&field) {
                fields.push(field);
            }
        };
        if rule.is_object() {
            match driver.as_str() {
                "codex" => add("setupMode"),
                "opencode" => add("serverUrl"),
                _ => {}
            }
            for var in items(&rule["environment"]) {
                let name = var_key(s(var, "name"));
                match driver.as_str() {
                    "codex" if name == "CODEX_HOME" => {
                        add("homePath");
                        add("shadowHomePath");
                    }
                    "claudeAgent" if name == "CLAUDE_CONFIG_DIR" => add("homePath"),
                    _ => {}
                }
            }
        }
        if ceiling {
            fields.push(json!("environment"));
        } else {
            fields.extend(
                items(&rule["environment"]).map(|v| json!(format!("environment.{}", s(v, "name")))),
            );
        }
        if !fields.is_empty() {
            summary["lockedInstanceFields"][driver] = Value::Array(fields);
        }
    }
    Ok((!summary.as_object().unwrap().is_empty()).then_some(summary))
}

struct Rule<'a> {
    pin: &'a Value,
    fields: &'a Value,
    ceiling: bool,
}
impl<'a> Rule<'a> {
    fn new(policy: &'a Policy, driver: &str) -> Option<Self> {
        let pin = pin(policy, driver);
        let ceiling = policy.document["limits"]["maxRuntimeMode"].is_string();
        (ceiling || pin.is_object()).then(|| Self {
            pin,
            ceiling,
            fields: &policy.summary["limits"]["providers"]["lockedInstanceFields"][driver],
        })
    }
    fn locked(&self, key: &str) -> bool {
        (self.ceiling && RUNTIME_FIELDS.contains(&key))
            || items(self.fields)
                .filter_map(Value::as_str)
                .filter_map(|s| s.strip_prefix("config."))
                .any(|field| {
                    field == key
                        || (field == "binaryPath" && key == "commandPath")
                        || (field == "launchArgs" && matches!(key, "args" | "commandArgs"))
                })
    }
    fn config(&self, cfg: &mut Value) {
        if !cfg.is_object() {
            *cfg = json!({});
        }
        let map = cfg.as_object_mut().unwrap();
        for key in RUNTIME_FIELDS.into_iter().chain(["setupMode"]) {
            if self.locked(key) {
                map.remove(key);
            }
            if let Some(value) = self.pin.get(key)
                && map.get(key).is_none_or(empty)
            {
                map.insert(key.to_owned(), value.clone());
            }
        }
    }
    fn environment(&self, source: &Value) -> Vec<Value> {
        let mut out: Vec<Value> = vec![];
        let mut pinned = items(&self.pin["environment"])
            .map(|var| json!({"name":var["name"],"value":var["value"],"sensitive":false}))
            .collect::<Vec<_>>();
        if !self.ceiling {
            let mut replaced = BTreeSet::new();
            for var in items(source) {
                let name = var_key(s(var, "name"));
                if name.eq_ignore_ascii_case(LAUNCH_OVERRIDE) {
                    continue;
                }
                if replaced.contains(&name) {
                    continue;
                }
                if let Some(i) = pinned.iter().position(|v| var_key(s(v, "name")) == name) {
                    let replacement = pinned.remove(i);
                    if self.pin["locked"] == true {
                        out.push(replacement);
                        replaced.insert(name);
                        continue;
                    }
                }
                out.push(var.clone());
            }
        }
        out.extend(pinned);
        out
    }
    fn overlay(&self, instance: &mut Value) {
        let mut cfg = instance["config"].clone();
        self.config(&mut cfg);
        if instance.get("config").is_some() || cfg.as_object().is_some_and(|m| !m.is_empty()) {
            instance["config"] = cfg;
        }
        let vars = self.environment(&instance["environment"]);
        if vars.is_empty() {
            instance.as_object_mut().unwrap().remove("environment");
        } else {
            instance["environment"] = Value::Array(vars);
        }
    }
    fn profile(&self, data: &mut Value) {
        self.config(data);
        let vars = self.environment(&data["environment"]);
        if vars.is_empty() {
            data.as_object_mut().unwrap().remove("environment");
        } else {
            data["environment"] = Value::Array(vars);
        }
    }
}
fn empty(value: &Value) -> bool {
    value.is_null() || value == "" || value.as_array().is_some_and(Vec::is_empty)
}
fn restore(data: &mut Value, field: &str, saved: Option<&Value>) {
    if let Some(old) = saved {
        data[field] = old.clone();
    } else if let Some(map) = data.as_object_mut() {
        map.remove(field);
    }
}

pub(super) fn apply_limits(policy: &Policy, settings: &mut Value) -> Result<()> {
    let backend = &policy.document["limits"]["providers"];
    if let Some(legacy) = settings.get_mut("providers").and_then(Value::as_object_mut) {
        for (driver, cfg) in legacy {
            if let Some(rule) = Rule::new(policy, driver) {
                rule.config(cfg);
                cfg.as_object_mut().unwrap().remove("environment");
            }
        }
    }
    for (driver, _) in object(&backend["instances"]) {
        if built_in(driver) && settings["providerInstances"].get(driver).is_none() {
            ensure!(
                settings["providerInstances"].is_null()
                    || settings["providerInstances"].is_object(),
                "Invalid provider instances"
            );
            settings["providerInstances"][driver] = json!({"driver":driver});
        }
    }
    if let Some(instances) = settings
        .get_mut("providerInstances")
        .and_then(Value::as_object_mut)
    {
        for (id, instance) in instances {
            ensure!(instance.is_object(), "Invalid provider instance");
            let driver = instance["driver"].as_str().unwrap_or(id);
            if let Some(rule) = Rule::new(policy, driver) {
                rule.overlay(instance);
            }
        }
    }
    if backend["allowedDrivers"].is_array() {
        settings["textGenerators"] = json!({});
        for key in [
            "sourceControlWriterModelSelection",
            "reviewGuideModelSelection",
        ] {
            if let Some(id) = settings[key]["instanceId"].as_str() {
                let driver = settings["providerInstances"][id]["driver"]
                    .as_str()
                    .unwrap_or(id);
                if !allowed_driver(policy, driver) {
                    settings[key] = Value::Null;
                }
            }
        }
    }
    Ok(())
}
// ACP registry metadata and cached credentials can add environment entries
// after the user profile was overlaid. Re-apply host policy just before spawn.
pub(crate) fn launch_environment(driver: &str, profile: &Value) -> Option<Vec<Value>> {
    let policy = active()?;
    let rule = Rule::new(policy, driver)?;
    Some(rule.environment(&profile["environment"]))
}
pub(crate) fn apply_profile(driver: &str, profile: &mut Value) {
    if let Some(policy) = active()
        && let Some(rule) = Rule::new(policy, driver)
    {
        rule.profile(profile);
    }
}

/// Unlike a shell the host does not expand variables, globs or substitutions.
fn tokenize(source: &str) -> Result<Vec<String>> {
    let mut chars = source.trim_start().chars().peekable();
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if ch == '\\'
                && q == '"'
                && chars
                    .peek()
                    .is_some_and(|next| matches!(next, '"' | '\\' | '$' | '\u{60}'))
            {
                word.push(chars.next().unwrap());
            } else {
                word.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            quoted = true;
        } else if ch.is_ascii_whitespace() || ch == '\u{b}' {
            if quoted || !word.is_empty() {
                out.push(std::mem::take(&mut word));
                quoted = false;
            }
        } else if ch == '\\'
            && chars
                .peek()
                .is_some_and(|n| n.is_whitespace() || matches!(n, '\'' | '"'))
        {
            word.push(chars.next().unwrap());
        } else {
            word.push(ch);
        }
    }
    ensure!(
        quote.is_none(),
        "Unclosed quote in managed launch arguments"
    );
    if quoted || !word.is_empty() {
        out.push(word);
    }
    ensure!(
        out.len() <= 256
            && out
                .iter()
                .all(|word| word.len() <= 16384 && !word.contains('\0')),
        "Invalid managed launch arguments"
    );
    Ok(out)
}
pub(crate) fn launch_args(driver: &str, profile: &Value) -> Result<Vec<String>> {
    check_driver(driver)?;
    // Preserve the unmanaged host's handling of arbitrary saved launchArgs.
    // Only execute an argument string pinned by the machine administrator.
    if let Some(policy) = active()
        && let Some(args) = pin(policy, driver)["launchArgs"].as_str()
        && profile["launchArgs"] == args
    {
        return tokenize(args);
    }
    Ok(Vec::new())
}

impl Rule<'_> {
    fn vet_config(&self, policy: &Policy, old: &Value, next: &mut Value) -> Result<()> {
        if !next.is_null() {
            ensure!(next.is_object(), "Expected provider settings");
        }
        for field in RUNTIME_FIELDS.into_iter().chain(["setupMode"]) {
            if !self.locked(field) && self.pin.get(field).is_none() {
                continue;
            }
            let sent = next.get(field);
            let saved = old.get(field);
            if sent == saved {
                continue;
            }
            let echo = sent == self.pin.get(field)
                || sent.is_none_or(empty) && self.pin.get(field).is_none()
                || field == "setupMode" && next[field] == "existing";
            if echo {
                restore(next, field, saved);
            } else {
                ensure!(
                    !self.locked(field),
                    policy.denied(&format!("changing provider {field}"))
                );
            }
        }
        Ok(())
    }
    fn vet_environment(&self, policy: &Policy, old: &Value, next: &mut Value) -> Result<()> {
        let sent = &next["environment"];
        if sent == &old["environment"] {
            return Ok(());
        }
        ensure!(
            sent.is_null() || sent.is_array(),
            "Expected a provider environment"
        );
        let mut kept = vec![];
        let mut replace = BTreeSet::new();
        let pinned = &self.pin["environment"];
        for item in items(sent) {
            let name = var_key(s(item, "name"));
            let variable = items(pinned).find(|v| var_key(s(v, "name")) == name);
            let echo = variable.is_some_and(|var| {
                var["value"] == item["value"]
                    && item["sensitive"] != true
                    && item["secret"].is_null()
            });
            let saved = items(&old["environment"]).any(|v| v == item);
            if self.ceiling
                || variable.is_some() && self.pin["locked"] == true
                || name.eq_ignore_ascii_case(LAUNCH_OVERRIDE)
            {
                ensure!(
                    echo || saved,
                    policy.denied("changing provider environment")
                );
                replace.insert(name);
            } else if echo {
                replace.insert(name);
            } else {
                kept.push(item.clone());
            }
        }
        if self.ceiling {
            restore(next, "environment", old.get("environment"));
            return Ok(());
        }
        // Hidden launch overrides and locked existing entries never go away
        // simply because the client did not or could not echo them.
        for entry in items(&old["environment"]) {
            let name = var_key(s(entry, "name"));
            if name.eq_ignore_ascii_case(LAUNCH_OVERRIDE)
                || replace.contains(&name)
                || self.pin["locked"] == true
                    && items(pinned).any(|p| var_key(s(p, "name")) == name)
            {
                kept.push(entry.clone());
            }
        }
        if kept.is_empty() && old.get("environment").is_none() {
            restore(next, "environment", None);
        } else {
            next["environment"] = Value::Array(kept);
        }
        Ok(())
    }
}

pub(super) fn check_changes(policy: &Policy, before: &Value, after: &mut Value) -> Result<()> {
    if let Some(legacy) = after.get_mut("providers").and_then(Value::as_object_mut) {
        for (driver, cfg) in legacy {
            let old = &before["providers"][driver];
            if cfg == old {
                continue;
            }
            if cfg["enabled"] == true && old["enabled"] != true {
                ensure!(allowed_driver(policy, driver), policy.denied(driver));
            }
            if let Some(rule) = Rule::new(policy, driver) {
                rule.vet_config(policy, old, cfg)?;
            }
        }
    }
    if let Some(instances) = after
        .get_mut("providerInstances")
        .and_then(Value::as_object_mut)
    {
        let mut implicit = vec![];
        for (id, next) in instances.iter_mut() {
            let old = &before["providerInstances"][id];
            if old == next {
                continue;
            }
            let driver = s(next, "driver").to_owned();
            let same = old["driver"] == driver;
            let previously_enabled = same && old["enabled"] != false;
            if next["enabled"] != false && !previously_enabled {
                ensure!(
                    allowed_driver(policy, &driver),
                    policy.denied(&format!("enabling {driver}"))
                );
            }
            let Some(rule) = Rule::new(policy, &driver) else {
                continue;
            };
            let old = if same { old } else { &Value::Null };
            let mut cfg = next["config"].clone();
            rule.vet_config(policy, &old["config"], &mut cfg)?;
            if old.get("config").is_none()
                && (cfg.is_null() || cfg.as_object().is_some_and(serde_json::Map::is_empty))
            {
                restore(next, "config", None);
            } else {
                next["config"] = cfg;
            }
            rule.vet_environment(policy, old, next)?;
            if old.is_null() && id == &driver && object(next).count() == 1 {
                implicit.push(id.clone());
            }
        }
        for key in implicit {
            instances.remove(&key);
        }
        if instances.is_empty() && before.get("providerInstances").is_none() {
            restore(after, "providerInstances", None);
        }
    }
    for (project, overrides) in object(&after["projectSettingsOverrides"]) {
        for (id, entry) in object(&overrides["providerInstances"]) {
            let driver = after["providerInstances"][id]["driver"]
                .as_str()
                .unwrap_or(id);
            if entry["enabled"] == true
                && before["projectSettingsOverrides"][project]["providerInstances"][id]["enabled"]
                    != true
            {
                ensure!(
                    allowed_driver(policy, driver),
                    policy.denied(&format!("enabling {driver}"))
                );
            }
        }
    }
    if policy.document["limits"]["providers"]["allowedDrivers"].is_array() {
        if before["textGenerators"] != after["textGenerators"] {
            ensure!(
                after["textGenerators"]
                    .as_object()
                    .is_some_and(serde_json::Map::is_empty),
                policy.denied("external text generators")
            );
            restore(after, "textGenerators", before.get("textGenerators"));
        }
        for key in [
            "sourceControlWriterModelSelection",
            "reviewGuideModelSelection",
        ] {
            if let Some(id) = before[key]["instanceId"].as_str() {
                let driver = before["providerInstances"][id]["driver"]
                    .as_str()
                    .unwrap_or(id);
                if !allowed_driver(policy, driver) && after[key].is_null() {
                    restore(after, key, before.get(key));
                }
            }
        }
    }
    Ok(())
}
