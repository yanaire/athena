//! v0.1.15 serverRuntimeStartup: only a newly bootstrapped thread uses a
//! project model. Opening an existing session must not reinterpret its choice.
use crate::config::providers;
use serde_json::{Value, json};

const MODEL: &str = "defaultModelSelection";

// ECMAScript's TrimmedNonEmptyString includes BOM but not NEL.
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

// Match contracts/modelSelection.ts. The Rust adapters consume options as
// a map, including when a T3 client saved [{ id, value }] instead.
fn decode(raw: &Value) -> Option<Value> {
    let instance = trim(raw.get("instanceId").unwrap_or(&raw["provider"]).as_str()?);
    providers::validate_instance_id(instance).ok()?;
    let model = trim(crate::required(raw, "model").ok()?);
    if model.is_empty() {
        return None;
    }
    let mut choice = json!({"instanceId":instance,"model":model});
    let mut options = json!({});
    let mut add = |id: &str, value: &Value| {
        let id = trim(id);
        if !id.is_empty() {
            if let Some(text) = value.as_str().map(trim).filter(|s| !s.is_empty()) {
                options[id] = json!(text);
            } else if value.is_boolean() {
                options[id] = value.clone();
            }
        }
    };
    match &raw["options"] {
        Value::Object(map) => {
            for (key, value) in map {
                add(key, value);
            }
        }
        Value::Array(rows) => {
            for entry in rows {
                add(entry["id"].as_str()?, &entry["value"]);
            }
        }
        Value::Null => return Some(choice),
        _ => return None,
    }
    choice["options"] = options;
    Some(choice)
}

// Use an instance id, never the first instance with a matching driver.
// Project settings cannot relax existing host or managed driver denials.
fn enabled(settings: &Value, scope: &Value, id: &str, discovered: bool) -> bool {
    let Ok(driver) = providers::driver(settings, id) else {
        return false;
    };
    let instance = &settings["providerInstances"][id];
    let local = scope["providerInstances"][id]["enabled"].as_bool();
    if instance["config"]["enabled"] == false || local == Some(false) {
        return false;
    }
    if !instance.is_object() && !providers::built_in(id) {
        return false;
    }
    // Preserve the host's built-in discovery only when there was no saved
    // model or instance configuration. Explicit denials above still apply.
    if discovered && instance.is_null() {
        return true;
    }
    local
        .or(instance["enabled"].as_bool())
        .or(instance["config"]["enabled"].as_bool())
        .unwrap_or(matches!(
            driver.as_str(),
            "codex" | "claudeAgent" | "acp" | "acpRegistry"
        ))
}

// shared/projectSettings.ts: hidden slugs suppress the project override,
// not the environment choice. An explicit custom model stays selectable.
fn hidden(settings: &Value, id: &str, model: &str) -> bool {
    let hidden = &settings["providerModelPreferences"][id]["hiddenModels"];
    let custom = &settings["providerInstances"][id]["config"]["customModels"];
    hidden
        .as_array()
        .is_some_and(|rows| rows.iter().any(|v| v == model))
        && !custom.as_array().is_some_and(|rows| {
            rows.iter()
                .any(|v| v.as_str().or(v["slug"].as_str()).map(trim) == Some(model))
        })
}

pub(super) fn model(settings: &Value, project: &Value, fallback: &Value) -> Option<Value> {
    let scope = &settings["projectSettingsOverrides"][project["id"].as_str()?];
    let locked = crate::policy::active().is_some_and(|policy| {
        policy.summary["lockedSettings"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|k| k == MODEL))
    });
    let scoped = scope.get(MODEL).or_else(|| {
        (!locked && settings["projectSettingsFolded"] != true && !project[MODEL].is_null())
            .then_some(&project[MODEL])
    });
    if let Some(choice) = scoped.and_then(decode) {
        let id = choice["instanceId"].as_str()?;
        if enabled(settings, scope, id, false) && !hidden(settings, id, choice["model"].as_str()?) {
            return Some(choice);
        }
    }
    let discovered = scoped.is_some_and(Value::is_null) || settings[MODEL].is_null();
    let choice = decode(if discovered {
        fallback
    } else {
        &settings[MODEL]
    })?;
    enabled(settings, scope, choice["instanceId"].as_str()?, discovered).then_some(choice)
}
