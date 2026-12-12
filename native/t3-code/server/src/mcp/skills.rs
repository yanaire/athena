//! Discover skill metadata without loading the instructions into chat.
use super::*;
use crate::config::providers;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
};

fn front(text: &str) -> Option<Value> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut data = String::new();
    for line in lines.take(128) {
        if line.trim() == "---" {
            return serde_yaml_ng::from_str(&data).ok();
        }
        data.push_str(line);
        data.push('\n');
    }
    None
}
fn scan(base: &Path, scope: &str, output: &mut BTreeMap<String, Value>) {
    let Ok(files) = fs::read_dir(base) else {
        return;
    };
    for file in files.flatten().take(1024) {
        let folder = file.path();
        let Some(fallback) = folder
            .file_name()
            .and_then(|v| v.to_str())
            .filter(|s| !s.starts_with('.'))
        else {
            continue;
        };
        let path = folder.join("SKILL.md");
        let Some(text) = bounded(&path, 512 * 1024) else {
            continue;
        };
        let Some(info) = front(&text) else { continue };
        let name = info["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback);
        if name.len() > 256 || name.chars().any(char::is_control) {
            continue;
        }
        let mut row = json!({"name":name,"path":path,"enabled":true,"scope":scope});
        if let Some(description) = info["description"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            row["description"] = json!(description.chars().take(1500).collect::<String>());
        }
        for (k, field) in [
            ("user-invocable", "userInvocable"),
            ("disable-model-invocation", "userInvocationOnly"),
        ] {
            if info[k].is_boolean() {
                row[field] = info[k].clone();
            }
        }
        output.entry(name.to_lowercase()).or_insert(row);
    }
}
pub(crate) fn provider_skills(driver: &str, cfg: &Value, cwd: Option<&Path>) -> Vec<Value> {
    let mut result = BTreeMap::new();
    let (folder, key) = match driver {
        "codex" => (".codex", "CODEX_HOME"),
        "claudeAgent" => (".claude", "CLAUDE_CONFIG_DIR"),
        "cursor" => (".cursor", "CURSOR_CONFIG_DIR"),
        "kiro" => (".kiro", "KIRO_HOME"),
        "opencode" => (".opencode", "OPENCODE_CONFIG_DIR"),
        "fx" => (".fx", "FX_HOME"),
        "muse" => (".muse", "MUSE_HOME"),
        "pi" => (".pi", "PI_CODING_AGENT_DIR"),
        "antigravity" => (".agent", "ANTIGRAVITY_HOME"),
        _ => (".agents", ""),
    };
    if let Some(root) = cwd {
        scan(&root.join(folder).join("skills"), "repo", &mut result);
        if folder != ".agents" {
            scan(&root.join(".agents/skills"), "repo", &mut result);
        }
    }
    if let Some(home) = env::home_dir() {
        let root = cfg["homePath"]
            .as_str()
            .map(|v| {
                v.strip_prefix("~/")
                    .map_or_else(|| PathBuf::from(v), |r| home.join(r))
            })
            .or_else(|| {
                (!key.is_empty())
                    .then(|| env::var_os(key))
                    .flatten()
                    .map(PathBuf::from)
            })
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                home.join(match driver {
                    "opencode" => ".config/opencode",
                    "pi" => ".pi/agent",
                    "antigravity" => ".gemini/antigravity",
                    _ => folder,
                })
            });
        if driver == "codex"
            && let Some(doc) = bounded(&root.join("config.toml"), 2 * 1024 * 1024)
                .and_then(|s| toml::from_str::<Value>(&s).ok())
        {
            let disabled = rows(&doc["skills"], "config")
                .iter()
                .filter(|v| v["enabled"] == false)
                .filter_map(|v| v["path"].as_str())
                .collect::<BTreeSet<_>>();
            scan(&root.join("skills"), "user", &mut result);
            scan(&home.join(".agents/skills"), "user", &mut result);
            result.retain(|_, v| !disabled.contains(s(v, "path")));
            return result.into_values().collect();
        }
        scan(&root.join("skills"), "user", &mut result);
        if folder != ".agents" {
            scan(&home.join(".agents/skills"), "user", &mut result);
        }
    }
    result.into_values().collect()
}

pub(super) fn collect(
    state: &Path,
    settings: &Value,
    cwd: Option<&Path>,
    disabled: &BTreeSet<String>,
    overrides: &Value,
) -> Vec<Value> {
    let mut groups = BTreeMap::<String, Value>::new();
    let mut ids = [
        "codex",
        "claudeAgent",
        "cursor",
        "opencode",
        "antigravity",
        "kiro",
        "pi",
        "muse",
        "fx",
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();
    ids.extend(entries(settings, "providerInstances").map(|(k, _)| k.as_str()));
    for instance in ids {
        let Ok(driver) = providers::driver(settings, instance) else {
            continue;
        };
        let cfg = providers::runtime(state, settings, instance);
        if providers::binary(&driver, &cfg).is_none() {
            continue;
        }
        for skill in provider_skills(&driver, &cfg, cwd) {
            let name = s(&skill, "name");
            let key = name.to_lowercase();
            let settings_enabled = !disabled.contains(&key);
            let enabled = toggle(&overrides["skills"], name).unwrap_or(settings_enabled);
            let row=groups.entry(key).or_insert_with(||{
                let mut row=json!({"name":name,"settingsEnabled":settings_enabled,"enabled":enabled,"providers":[]});
                if skill["description"].is_string(){row["description"]=skill["description"].clone();}
                row
            });
            row["providers"]
                .as_array_mut()
                .unwrap()
                .push(json!(instance));
        }
    }
    groups.into_values().collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_has_no_instructions() {
        let row=front("---\r\nname: tester\r\ndescription: >\r\n  A test\r\n  skill\r\n---\r\nuser-private-body").unwrap();
        assert_eq!(row["name"], "tester");
        assert_eq!(s(&row, "description").trim(), "A test skill");
        assert!(!row.to_string().contains("user-private-body"));
    }
}
