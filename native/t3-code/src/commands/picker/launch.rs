//! Seed a newly-created desktop thread; do not reinterpret existing conversations.
//! The host's bootstrap::model covers first startup, not orchestration.launchThread.
use super::*;

const MODEL: &str = "defaultModelSelection";

fn trimmed(value: &Value) -> Option<&str> {
    let text = value
        .as_str()?
        .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
    (!text.is_empty()).then_some(text)
}

// Accept the legacy provider field only when there is no instanceId. The
// adapters consume option maps, even if a T3 client saved [{id, value}].
fn decode(raw: &Value) -> Option<Value> {
    let id = trimmed(raw.get("instanceId").unwrap_or(&raw["provider"]))?;
    if !valid_instance_id(id) {
        return None;
    }
    let mut selection = json!({"instanceId":id,"model":trimmed(&raw["model"])?});
    let mut options = serde_json::Map::new();
    let mut add = |name: &str, value: &Value| {
        if !name.is_empty() {
            if let Some(t) = trimmed(value) {
                options.insert(name.into(), json!(t));
            } else if value.is_boolean() {
                options.insert(name.into(), value.clone());
            }
        }
    };
    match &raw["options"] {
        Value::Object(entries) => {
            for (key, value) in entries {
                add(key.trim(), value);
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                add(trimmed(&entry["id"])?, &entry["value"]);
            }
        }
        Value::Null => return Some(selection),
        _ => return None,
    }
    selection["options"] = Value::Object(options);
    Some(selection)
}

// A saved disable or hidden project default yields to the environment.
// A missing catalog, offline provider or duplicate must NOT change accounts.
fn suppressed(settings: &Value, scope: &Value, selection: &Value) -> bool {
    let id = s(selection, "instanceId");
    let slug = s(selection, "model");
    let entry = &settings["providerInstances"][id];
    let driver = entry["driver"].as_str().unwrap_or(id);
    let hidden = rows(&settings["providerModelPreferences"][id], "hiddenModels")
        .iter()
        .any(|v| v == slug);
    let custom = rows(&entry["config"], "customModels")
        .iter()
        .any(|v| trimmed(v).or_else(|| trimmed(&v["slug"])) == Some(slug));
    (hidden && !custom)
        || scope["providerInstances"][id]["enabled"] == false
        || entry["enabled"] == false
        || entry["config"]["enabled"] == false
        || settings["providers"][driver]["enabled"] == false
}

fn select(config: &Value, project_id: &str, row: &Value, carry: &Value) -> Option<Value> {
    let settings = &config["settings"];
    let scopes = &settings["projectSettingsOverrides"];
    let scope = &scopes[project_id];
    if project_id.trim().is_empty()
        || (!scopes.is_null() && !scopes.is_object())
        || (!scope.is_null() && !scope.is_object())
        || row
            .get("environmentId")
            .is_some_and(|v| v != &config["environment"]["environmentId"])
        || !row["deletedAt"].is_null()
        || !row["archivedAt"].is_null()
    {
        return None;
    }
    let locked = Policy::from_config(config).locked(MODEL);
    // The host applies managed defaults before returning config. A legacy
    // aggregate on the project cannot undo a lock or a subsequent reset.
    let scoped = if locked {
        None
    } else {
        scope.get(MODEL).or_else(|| {
            (settings["projectSettingsFolded"] != true && !row[MODEL].is_null())
                .then_some(&row[MODEL])
        })
    };
    let environment = &settings[MODEL];
    let preferred = match scoped {
        Some(Value::Null) => None,
        Some(raw) => {
            let choice = decode(raw)?;
            if suppressed(settings, scope, &choice) {
                (!environment.is_null()).then_some(environment)
            } else {
                Some(raw)
            }
        }
        None => (!environment.is_null()).then_some(environment),
    };
    let catalog = items(config, project_id);
    if let Some(raw) = preferred.or_else(|| (!carry.is_null()).then_some(carry)) {
        let choice = decode(raw)?;
        return catalog
            .iter()
            .any(|item| {
                item.local_environment
                    && choice["instanceId"] == item.key.instance
                    && choice["model"] == item.key.slug
            })
            .then_some(choice);
    }
    let first = catalog.iter().find(|i| i.local_environment)?;
    Some(json!({"instanceId":first.key.instance,"model":first.key.slug}))
}

impl App {
    pub(crate) fn new_thread_selection(&self, project: &str) -> Option<Value> {
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock) {
            return None;
        }
        let mut projects = rows(&self.shell, "projects")
            .iter()
            .filter(|row| row["id"] == project);
        // An Open/NewProject reply can precede its first Shell projection.
        let row = projects.next().unwrap_or(&Value::Null);
        if projects.next().is_some() {
            return None;
        }
        let previous = &self.detail["thread"]["modelSelection"];
        let active = self.selection();
        let carry = if self.provider.is_empty()
            || self.model.is_empty()
            || (previous["options"].is_array()
                && active["options"].is_null()
                && previous["instanceId"] == self.provider
                && previous["model"] == self.model)
        {
            previous
        } else {
            &active
        };
        let selection = select(&self.config, project, row, carry)?;
        self.jobs.provider_catalog_ready(clock).then_some(selection)
    }
}

#[cfg(test)]
mod tests;
