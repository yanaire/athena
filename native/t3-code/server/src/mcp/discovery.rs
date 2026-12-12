//! Import candidates only. Never execute the commands or return the
//! written values of an agent's headers and environment variables.
use super::*;
use regex::Regex;
use std::{collections::BTreeMap, env, sync::LazyLock};
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:Bearer|Basic|Token) )?\$\{(?:env:)?[A-Za-z_][A-Za-z0-9_]*\}$").unwrap()
});

fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
fn convert(name: &str, entry: &Value, codex: bool, source: &Value) -> Option<Value> {
    let mut source = source.clone();
    if flag(entry, "disabled") || entry["enabled"] == false {
        source["disabled"] = json!(true);
    }
    let mut row = json!({"name":name,"valuesToEnter":[],"dropped":[],"sources":[source]});
    let mut enter = Vec::new();
    let keys = if codex {
        &[
            "command",
            "args",
            "env",
            "env_vars",
            "url",
            "http_headers",
            "env_http_headers",
            "bearer_token_env_var",
            "enabled",
        ][..]
    } else {
        &[
            "command",
            "args",
            "env",
            "type",
            "url",
            "serverUrl",
            "httpUrl",
            "headers",
            "enabled",
            "disabled",
        ]
    };
    row["dropped"] = json!(
        entry
            .as_object()?
            .keys()
            .filter(|k| !keys.contains(&k.as_str()))
            .collect::<Vec<_>>()
    );
    let cmd = entry["command"].as_str().filter(|c| !c.trim().is_empty());
    let header = cmd.is_none();
    let variables = if !header {
        "env"
    } else if codex {
        "http_headers"
    } else {
        "headers"
    };
    let mut values = BTreeMap::new();
    let mut put = |key: &str, value: String, sensitive: bool| {
        let name = if header {
            key.to_ascii_lowercase()
        } else {
            key.into()
        };
        values
            .entry(name)
            .or_insert_with(|| json!({"name":key,"value":value,"sensitive":sensitive}));
    };
    for (k, v) in entries(entry, variables) {
        let Some(text) = v.as_str() else { continue };
        if REFERENCE.is_match(text) {
            put(k, text.into(), false);
        } else {
            enter.push(if header {
                format!("{k} header")
            } else {
                k.into()
            });
            put(k, String::new(), true);
        }
    }
    if let Some(command) = cmd {
        if codex {
            for key in rows(entry, "env_vars")
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| plain(s))
            {
                put(key, format!("\x24{{{key}:-}}"), false);
            }
        }
        let args = rows(entry, "args")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        row["transport"] = json!({"type":"stdio","command":command,"args":args,"env":values.into_values().collect::<Vec<_>>()});
    } else {
        let url = ["url", "serverUrl", "httpUrl"]
            .iter()
            .find_map(|k| entry[k].as_str().filter(|s| !s.trim().is_empty()))?;
        if entry["type"] == "sse" {
            row["unsupported"] = json!("sse");
        } else {
            if codex {
                if let Some(key) = entry["bearer_token_env_var"].as_str().filter(|s| plain(s)) {
                    put("Authorization", format!("Bearer \x24{{{key}}}"), false);
                }
                for (name, v) in entries(entry, "env_http_headers") {
                    if let Some(key) = v.as_str().filter(|s| plain(s)) {
                        put(name, format!("\x24{{{key}:-}}"), false);
                    }
                }
            }
            row["transport"] =
                json!({"type":"http","url":url,"headers":values.into_values().collect::<Vec<_>>()});
        }
    }
    row["valuesToEnter"] = json!(enter);
    Some(row)
}

fn collect(all: &mut BTreeMap<String, Value>, source: &Value, doc: &Value) {
    let codex = source["driver"] == "codex";
    let group = if codex { "mcp_servers" } else { "mcpServers" };
    let mut sets = vec![(source.clone(), doc)];
    if source["driver"] == "claudeAgent" {
        for (project, scope) in entries(doc, "projects") {
            let mut source = source.clone();
            source["project"] = json!(project);
            sets.push((source, scope));
        }
    }
    for (src, set) in sets {
        for (name, v) in entries(set, group) {
            let Some(row) = convert(name, v, codex, &src) else {
                continue;
            };
            let key = json!([name, row["transport"], row["unsupported"]]).to_string();
            if let Some(previous) = all.get_mut(&key) {
                for prop in ["dropped", "sources"] {
                    for v in rows(&row, prop) {
                        if !rows(previous, prop).contains(v) {
                            previous[prop].as_array_mut().unwrap().push(v.clone());
                        }
                    }
                }
            } else {
                all.insert(key, row);
            }
        }
    }
}

pub(crate) fn servers() -> Result<Value> {
    let home = env::home_dir().context("No home directory")?;
    let mut all = BTreeMap::new();
    for (agent, driver, var, dir, file) in [
        (
            "Claude",
            "claudeAgent",
            "CLAUDE_CONFIG_DIR",
            "",
            ".claude.json",
        ),
        ("Codex", "codex", "CODEX_HOME", ".codex", "config.toml"),
        (
            "Grok Build",
            "cursor",
            "CURSOR_CONFIG_DIR",
            ".cursor",
            "mcp.json",
        ),
        ("Kiro", "kiro", "", ".kiro/settings", "mcp.json"),
        (
            "Antigravity",
            "antigravity",
            "",
            ".gemini/antigravity",
            "mcp_config.json",
        ),
        ("fx", "fx", "FX_HOME", ".fx", "mcp.json"),
    ] {
        let folder = (!var.is_empty())
            .then(|| env::var_os(var))
            .flatten()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(dir));
        let path = folder.join(file);
        let Some(text) = bounded(&path, 4 * 1024 * 1024) else {
            continue;
        };
        let doc = if driver == "codex" {
            toml::from_str::<Value>(&text).ok()
        } else {
            json5::from_str(&text).ok()
        };
        let Some(doc) = doc else {
            continue;
        };
        let display = path
            .strip_prefix(&home)
            .map(|tail| Path::new("~").join(tail))
            .unwrap_or(path);
        collect(
            &mut all,
            &json!({"agent":agent,"driver":driver,"file":display}),
            &doc,
        );
    }
    Ok(json!({"servers":all.into_values().collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_only_plain_references_and_merges_sources() {
        let mut all = BTreeMap::new();
        let literal = "Bearer \x24{API_KEY:-do-not-emit}";
        let value = json!({"url":"https://example.invalid/mcp","headers":{"Authorization":literal,"X-Token":"\x24{env:KEY}"},"timeout":30});
        let file =
            json!({"mcpServers":{"one":value},"projects":{"a":{"mcpServers":{"one":value}}}});
        collect(&mut all, &json!({"driver":"claudeAgent"}), &file);
        assert_eq!(all.len(), 1);
        let row = all.into_values().next().unwrap();
        assert_eq!(rows(&row, "sources").len(), 2);
        assert_eq!(row["dropped"], json!(["timeout"]));
        assert_eq!(row["valuesToEnter"], json!(["Authorization header"]));
        assert!(!row.to_string().contains("do-not-emit"));
        assert!(row.to_string().contains("\x24{env:KEY}"));
        let row=convert("two",&json!({"url":"https://example.invalid/mcp","bearer_token_env_var":"TOKEN","env_http_headers":{"authorization":"AUTH"}}),true,&json!({})).unwrap();
        assert_eq!(
            row["transport"]["headers"],
            json!([{"name":"Authorization","value":"Bearer \x24{TOKEN}","sensitive":false}])
        );
    }
}
