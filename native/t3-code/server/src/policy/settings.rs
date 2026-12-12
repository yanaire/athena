use super::*;

fn get<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(data, |value, key| value.get(key))
}
fn put(data: &mut Value, key: &str, value: Option<&Value>) {
    let mut parts = key.split('.').peekable();
    let mut target = data;
    while let Some(name) = parts.next() {
        if !target.is_object() {
            if value.is_none() {
                return;
            }
            *target = json!({});
        }
        let map = target.as_object_mut().unwrap();
        if parts.peek().is_none() {
            if let Some(v) = value {
                map.insert(name.to_owned(), v.clone());
            } else {
                map.remove(name);
            }
            return;
        }
        if value.is_none() && !map.contains_key(name) {
            return;
        }
        target = map.entry(name).or_insert_with(|| json!({}));
    }
}
// An echoed nested overlay must not turn an absent preference into an empty
// object. Keep user-owned containers, including intentionally empty maps.
fn restore_path(before: &Value, after: &mut Value, path: &str) {
    put(after, path, get(before, path));
    let mut cursor = path;
    while let Some((parent, _)) = cursor.rsplit_once('.') {
        if get(before, parent).is_some()
            || !get(after, parent)
                .and_then(Value::as_object)
                .is_some_and(serde_json::Map::is_empty)
        {
            break;
        }
        put(after, parent, None);
        cursor = parent;
    }
}
fn discard_inherited(before: &Value, after: &mut Value, path: &str, value: &Value) {
    if get(before, path).is_none() && get(after, path) == Some(value) {
        restore_path(before, after, path);
    } else if get(after, path).is_some_and(Value::is_object) {
        for (name, child) in object(value) {
            discard_inherited(before, after, &format!("{path}.{name}"), child);
        }
    }
}
fn credential(value: &Value) -> bool {
    if value["sensitive"] == true && !s(value, "value").is_empty() && value["valueRedacted"] != true
    {
        return true;
    }
    items(value).any(credential)
        || object(value).any(|(key, data)| {
            (matches!(
                key.as_str(),
                "apiKey" | "password" | "privateKey" | "accessToken" | "refreshToken"
            ) && data.as_str().is_some_and(|s| !s.is_empty()))
                || credential(data)
        })
}
fn branch(path: &str) -> bool {
    let prefix = format!("{path}.");
    object(&SCHEMAS["defaults"]).any(|(key, _)| key.starts_with(&prefix))
        || items(&SCHEMAS["noDefault"])
            .filter_map(Value::as_str)
            .any(|key| key.starts_with(&prefix))
}
fn valid_structure(path: &str, value: &Value) -> bool {
    !branch(path)
        || (value.is_object()
            && object(value).all(|(name, child)| {
                let key = format!("{path}.{name}");
                known_key(&key) && valid_structure(&key, child)
            }))
}
fn adds_keys(before: &Value, value: &Value) -> bool {
    before.is_object()
        && object(value)
            .any(|(name, child)| before.get(name).is_none_or(|saved| adds_keys(saved, child)))
}
fn known_key(path: &str) -> bool {
    let head = path.split('.').next().unwrap_or_default();
    let defaults = &SCHEMAS["defaults"];
    if !path
        .split('.')
        .all(|name| !name.is_empty() && !matches!(name, "__proto__" | "prototype" | "constructor"))
    {
        return false;
    }
    if items(&SCHEMAS["noDefault"]).any(|name| name == path)
        || defaults.get(path).is_some()
        || branch(path)
    {
        return true;
    }
    // Open maps may be managed at an entry boundary but cannot be walked
    // through arrays, optional primitives, or provider-specific internals.
    let key = &SCHEMAS["settings"]["properties"][head];
    defaults.get(head).is_some()
        && path.split('.').count() == 2
        && (items(&key["anyOf"]).any(|v| v["additionalProperties"].is_object())
            || key["additionalProperties"].is_object())
}
fn defaults(target: &mut Value, value: &Value) {
    if let Some(owner) = target.as_object_mut()
        && let Some(entries) = value.as_object()
    {
        for (key, default) in entries {
            if let Some(saved) = owner.get_mut(key) {
                defaults(saved, default);
            } else {
                owner.insert(key.to_string(), default.clone());
            }
        }
    }
}

impl Policy {
    pub(super) fn validate_settings(&mut self) -> Result<()> {
        let entries = &self.document["settings"];
        let mut checked = json!({});
        for (key, value) in object(&SCHEMAS["defaults"]) {
            put(&mut checked, key, Some(value));
        }
        let built_in = checked.clone();
        let mut locks = vec![];
        for (key, setting) in object(entries) {
            ensure!(known_key(key), "Unknown or unmanageable setting {key}");
            ensure!(
                !object(entries).any(|(other, _)| other.starts_with(&format!("{key}."))),
                "Overlapping managed setting {key}"
            );
            let item = &setting["value"];
            let holds_speech_key = if key == "cloudSpeechCredentials" {
                object(item).any(|(_, v)| v.as_str().is_some_and(|s| !s.is_empty()))
            } else {
                key.starts_with("cloudSpeechCredentials.")
                    && item.as_str().is_some_and(|s| !s.is_empty())
            };
            ensure!(
                !credential(item) && !holds_speech_key,
                "Credentials cannot be deployed in a managed setting"
            );
            if let Some(default) = SCHEMAS["defaults"].get(key) {
                ensure!(
                    default.is_null() || !item.is_null(),
                    "Invalid null for {key}"
                );
            }
            if key == "providerInstances" {
                for (id, instance) in object(item) {
                    crate::config::providers::validate_instance(id, instance)?;
                }
            } else if let Some(id) = key.strip_prefix("providerInstances.") {
                crate::config::providers::validate_instance(id, item)?;
            }
            ensure!(
                valid_structure(key, item),
                "Unknown or invalid field in {key}"
            );
            if key == "defaultRuntimeMode"
                && let Some(mode) = item.as_str()
            {
                ensure!(
                    self.mode(mode),
                    "Default runtime mode exceeds the allowed maximum"
                );
            }
            if setting["locked"] == true {
                if key.starts_with("storageCleanup.worktree") || key == "storageCleanup" {
                    ensure!(
                        entries["worktreeCleanup"]["locked"] == true,
                        "Lock worktreeCleanup together with storage cleanup rules"
                    );
                }
                locks.push(key.clone());
            } else {
                let adds_entry = get(&built_in, key)
                    .map_or_else(|| key.contains('.'), |base| adds_keys(base, item));
                ensure!(!adds_entry, "Lock {key} to add a managed entry");
            }
            put(&mut checked, key, Some(item));
        }
        if object(entries).next().is_some() {
            validate("settings", &checked)?;
        }
        self.summary["lockedSettings"] = json!(locks);
        Ok(())
    }
    fn project_override(key: &str) -> bool {
        let head = key.split('.').next().unwrap_or_default();
        items(&SCHEMAS["overrides"]).any(|key| key == head)
    }
    pub(super) fn apply_settings(&self, settings: &mut Value) -> Result<()> {
        ensure!(settings.is_object(), "Expected settings map");
        for (key, rule) in object(&self.document["settings"]) {
            let locked = rule["locked"] == true;
            if key == "idleCompaction"
                && !locked
                && settings.get("compactIdleThreads").is_some()
                && settings.get("idleCompaction").is_none()
            {
                continue;
            }
            if locked || get(settings, key).is_none() {
                put(settings, key, Some(&rule["value"]));
            } else if let Some(saved) = get(settings, key) {
                let mut next = saved.clone();
                defaults(&mut next, &rule["value"]);
                put(settings, key, Some(&next));
            }
            if locked {
                if Self::project_override(key)
                    && let Some(projects) = settings
                        .get_mut("projectSettingsOverrides")
                        .and_then(Value::as_object_mut)
                {
                    for project in projects.values_mut() {
                        if project.get(key.split('.').next().unwrap()).is_some() {
                            put(project, key, Some(&rule["value"]));
                        }
                    }
                }
                if let Some(key) = legacy(key) {
                    settings[key] = json!({});
                }
            }
        }
        if self.document["settings"].get("idleCompaction").is_some()
            && settings["idleCompaction"].is_string()
        {
            settings["compactIdleThreads"] =
                json!(settings["idleCompaction"] == "beforeCacheExpires");
        }
        let clamp = |data: &mut Value| {
            if data["defaultRuntimeMode"]
                .as_str()
                .is_some_and(|mode| !self.mode(mode))
            {
                data["defaultRuntimeMode"] = self.summary["limits"]["maxRuntimeMode"].clone();
            }
        };
        clamp(settings);
        if let Some(projects) = settings
            .get_mut("projectSettingsOverrides")
            .and_then(Value::as_object_mut)
        {
            for project in projects.values_mut() {
                clamp(project);
            }
        }
        if !self.allows("previewTunnel") {
            settings["enablePreviewTunnel"] = json!(false);
        }
        if !self.allows("telemetry") {
            settings["observability"] = json!({});
        }
        Ok(())
    }

    pub(super) fn check_changes(
        &self,
        before: &Value,
        after: &mut Value,
        patch: &Value,
    ) -> Result<()> {
        for (key, rule) in object(&self.document["settings"]) {
            let value = &rule["value"];
            if rule["locked"] != true {
                // A full-form client may echo an inherited default. Keep
                // omitted keys omitted while preserving explicit choices.
                if key == "idleCompaction"
                    && before.get(key).is_none()
                    && patch.get(key) == Some(value)
                    && patch["compactIdleThreads"] == (value == "beforeCacheExpires")
                {
                    restore_path(before, after, "compactIdleThreads");
                }
                discard_inherited(before, after, key, value);
                continue;
            }
            self.vet_lock(before, after, patch, key, value)?;
            if Self::project_override(key)
                && let Some(projects) = after
                    .get_mut("projectSettingsOverrides")
                    .and_then(Value::as_object_mut)
            {
                for (id, entry) in projects {
                    self.vet_lock(
                        &before["projectSettingsOverrides"][id],
                        entry,
                        &patch["projectSettingsOverrides"][id],
                        key,
                        value,
                    )?;
                }
            }
            if let Some(store) = legacy(key)
                && let Some(sent) = patch.get(store)
            {
                ensure!(
                    sent.is_object() && object(sent).all(|(_, v)| v == value),
                    self.denied(key)
                );
                put(after, store, before.get(store));
            }
            if key == "idleCompaction"
                && let Some(sent) = patch.get("compactIdleThreads")
            {
                ensure!(sent == (value == "beforeCacheExpires"), self.denied(key));
                put(
                    after,
                    "compactIdleThreads",
                    before.get("compactIdleThreads"),
                );
            }
        }
        self.vet_mode(before, after, patch)?;
        if let Some(projects) = after
            .get_mut("projectSettingsOverrides")
            .and_then(Value::as_object_mut)
        {
            for (id, entry) in projects {
                self.vet_mode(
                    &before["projectSettingsOverrides"][id],
                    entry,
                    &patch["projectSettingsOverrides"][id],
                )?;
            }
        }
        if !self.allows("previewTunnel")
            && let Some(value) = patch.get("enablePreviewTunnel")
        {
            ensure!(value == false, self.denied("preview tunnel"));
            put(
                after,
                "enablePreviewTunnel",
                before.get("enablePreviewTunnel"),
            );
        }
        if !self.allows("telemetry") && patch.get("observability").is_some() {
            ensure!(
                object(&patch["observability"]).next().is_none(),
                self.denied("telemetry")
            );
            put(after, "observability", before.get("observability"));
        }
        Ok(())
    }
    fn vet_lock(
        &self,
        before: &Value,
        after: &mut Value,
        patch: &Value,
        key: &str,
        value: &Value,
    ) -> Result<()> {
        let saved = get(before, key);
        if let Some(sent) = get(patch, key) {
            ensure!(matches_lock(sent, value), self.denied(key));
        }
        if let Some(sent) = get(after, key) {
            ensure!(
                saved == Some(sent) || matches_lock(sent, value),
                self.denied(key)
            );
        }
        restore_path(before, after, key);
        Ok(())
    }
    fn vet_mode(&self, before: &Value, after: &mut Value, patch: &Value) -> Result<()> {
        const FIELD: &str = "defaultRuntimeMode";
        if let Some(mode) = patch[FIELD].as_str() {
            ensure!(self.mode(mode), self.denied(mode));
            if before[FIELD].as_str().is_some_and(|old| !self.mode(old))
                && self.summary["limits"]["maxRuntimeMode"] == mode
            {
                put(after, FIELD, before.get(FIELD));
            }
        }
        Ok(())
    }
}
fn legacy(key: &str) -> Option<&'static str> {
    match key {
        "enableAgentBrowserAccess" => Some("projectAgentBrowserAccessOverrides"),
        "defaultAutoPull" => Some("projectAutoPullOverrides"),
        "defaultProjectScripts" => Some("projectScriptOverrides"),
        _ => None,
    }
}
fn matches_lock(sent: &Value, locked: &Value) -> bool {
    if sent.is_object() && locked.is_object() {
        object(sent).all(|(key, value)| {
            locked
                .get(key)
                .is_some_and(|child| matches_lock(value, child))
        })
    } else {
        sent == locked
    }
}
