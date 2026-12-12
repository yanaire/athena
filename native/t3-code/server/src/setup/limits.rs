//! Provider quota snapshots. Keep the last complete reading when a protocol
//! emits only one time window during a turn.
use super::*;
use crate::now;
use std::path::{Path, PathBuf};

fn epoch(value: &Value) -> Option<String> {
    let seconds = value.as_i64().filter(|v| *v > 0)?;
    Some(timestamp(
        time::OffsetDateTime::from_unix_timestamp(seconds).ok()?,
    ))
}

pub(super) fn codex(frame: &Value, previous: Option<&Value>) -> Option<Value> {
    let stats = frame["rateLimitsByLimitId"]
        .get("codex")
        .unwrap_or(&frame["rateLimits"]);
    if stats["limitId"].as_str().is_some_and(|s| s != "codex") {
        return None;
    }
    let mut out = previous.cloned().unwrap_or_else(|| json!({"windows":[]}));
    let list = out["windows"].as_array_mut()?;
    let free = matches!(stats["planType"].as_str(), Some("free" | "go"));
    for (key, duration) in [
        ("primary", if free { 43200 } else { 300 }),
        ("secondary", 10080),
        ("individualLimit", 43200),
    ] {
        let data = &stats[key];
        let individual = key == "individualLimit";
        let percent = if individual {
            data["remainingPercent"].as_f64().map(|v| 100. - v)
        } else {
            data["usedPercent"].as_f64()
        };
        let Some(used) = percent else {
            continue;
        };
        let minutes = data["windowDurationMins"].as_u64().unwrap_or(duration);
        let (kind, label) = if individual {
            ("monthly", "Monthly credit limit")
        } else if minutes >= 43200 {
            ("monthly", "Monthly")
        } else if minutes >= 10080 {
            ("weekly", "Weekly")
        } else {
            ("session", "Session")
        };
        let id = if individual { "individual" } else { key };
        let mut item = json!({"id":id,"kind":kind,"label":label,"usedPercent":used.clamp(0.,100.)});
        if !individual {
            item["windowDurationMins"] = json!(minutes);
        }
        if let Some(ts) = epoch(&data["resetsAt"]) {
            item["resetsAt"] = json!(ts);
        }
        if let Some(current) = list.iter_mut().find(|v| v["id"] == id) {
            *current = item;
        } else {
            list.push(item);
        }
    }
    let summary = &frame["rateLimitResetCredits"];
    if let Some(n) = summary["availableCount"].as_u64() {
        let mut credits = json!({"availableCount":n});
        if let Some(at) = summary["credits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["status"] == "available")
            .filter_map(|v| epoch(&v["expiresAt"]))
            .min()
        {
            credits["nextExpiresAt"] = json!(at);
        }
        out["resetCredits"] = credits;
    }
    out["checkedAt"] = json!(now());
    Some(out)
}

pub(crate) fn codex_notification(turn: &crate::worker::Turn, params: &Value) -> Result<()> {
    let host = &turn.host;
    let lookup = identity(&turn.driver, &turn.profile);
    host.database.edit_records(|db| {
        let last = crate::db::records::read(db, "provider-limits", &lookup)?;
        if let Some(snapshot) = codex(params, last.as_ref()) {
            crate::db::records::put(db, "provider-limits", &lookup, &snapshot)?;
        }
        Ok(())
    })?;
    host.database.config_changes.send_modify(|rev| *rev += 1);
    Ok(())
}

pub(super) fn config_dir(profile: &Value) -> Option<PathBuf> {
    let path = profile["environment"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|e| e["name"] == "CLAUDE_CONFIG_DIR")
        .and_then(|v| v["value"].as_str())
        .or_else(|| profile["homePath"].as_str())
        .filter(|p| !p.trim().is_empty());
    if let Some(p) = path {
        if let Some(rel) = p.strip_prefix("~/") {
            return Some(std::env::home_dir()?.join(rel));
        }
        let path = PathBuf::from(p);
        return path.is_absolute().then_some(path);
    }
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".claude")))
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) fn claude_modes(profile: &Value, cwd: &Path) -> Vec<Value> {
    let mut paths = vec![];
    #[cfg(target_os = "macos")]
    paths.push((
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json"),
        "managed-settings",
    ));
    #[cfg(target_os = "linux")]
    paths.push((
        PathBuf::from("/etc/claude-code/managed-settings.json"),
        "managed-settings",
    ));
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("ProgramFiles") {
        paths.push((
            PathBuf::from(base).join("ClaudeCode/managed-settings.json"),
            "managed-settings",
        ));
    }
    if let Some(home) = config_dir(profile) {
        paths.push((home.join("remote-settings.json"), "managed-settings"));
        paths.push((home.join("settings.json"), "user-settings"));
    }
    for file in ["settings.json", "settings.local.json"] {
        paths.push((cwd.join(".claude").join(file), "project-settings"));
    }
    let mut result = vec![];
    for (file, reason) in paths {
        let Some(data) = read_json(&file) else {
            continue;
        };
        let perms = &data["permissions"];
        for (mode, disabled) in [
            (
                "auto",
                data["disableAutoMode"] == "disable" || perms["disableAutoMode"] == "disable",
            ),
            (
                "full-access",
                perms["disableBypassPermissionsMode"] == "disable",
            ),
        ] {
            if disabled && !result.iter().any(|v: &Value| v["mode"] == mode) {
                result.push(json!({"mode":mode,"reason":reason}));
            }
        }
    }
    result
}

impl Host {
    pub(crate) fn mode_limits(&self, input: &Value) -> Result<Value> {
        let settings = self.database.settings()?;
        let instance = required(input, "instanceId")?;
        let driver = providers::driver(&settings, instance)?;
        let cwd = self.roots.resolve(Path::new(required(input, "cwd")?))?;
        let limits = if driver == "claudeAgent" {
            claude_modes(&providers::config(&settings, instance), &cwd)
        } else {
            vec![]
        };
        Ok(json!({"limits":limits}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_updates_preserve_the_other_window_and_credits() {
        let full=codex(&json!({"rateLimits":{"primary":{"usedPercent":20},"secondary":{"usedPercent":51}},"rateLimitResetCredits":{"availableCount":1}}),None).unwrap();
        let current = codex(
            &json!({"rateLimits":{"primary":{"usedPercent":105}}}),
            Some(&full),
        )
        .unwrap();
        assert_eq!(current["windows"][0]["usedPercent"], 100.);
        assert_eq!(current["windows"][1]["id"], "secondary");
        assert_eq!(current["resetCredits"]["availableCount"], 1);
        assert!(codex(&json!({"rateLimits":{"limitId":"model-specific"}}), None).is_none());
    }
}
