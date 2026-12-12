//! CLI-only policy tools. Reading a draft never changes the policy installed
//! for the host. The local status socket exposes just its identity, not values.
use super::{Policy, SCHEMAS, current, object, platform};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};
use uuid::Uuid;

/// Command-line entry point, before re-exec, profile creation or opening a DB.
pub fn validate_startup() -> Result<(), ExitCode> {
    current().map(|_| ()).map_err(|error| {
        eprintln!("{error}. T3 Code will not start until an administrator fixes this.");
        ExitCode::from(77)
    })
}

fn expand(path: &Path) -> Result<PathBuf> {
    if let Ok(rest) = path.strip_prefix("~") {
        return Ok(std::env::home_dir().context("Cannot expand ~")?.join(rest));
    }
    Ok(path.to_owned())
}

fn draft(path: &Path) -> Result<Policy> {
    platform::file(&expand(path)?)?
        .with_context(|| format!("No policy file at {}.", path.display()))
}

// Effect encodes struct fields in declaration order. Free-form JSON records
// have deterministic key ordering in the Rust host. Ignore file whitespace.
fn encode(section: &str, value: &Value) -> String {
    let fields: &[&str] = match section {
        "policy" => &[
            "schemaVersion",
            "organization",
            "supportUrl",
            "settings",
            "limits",
        ],
        "limits" => &[
            "maxRuntimeMode",
            "clients",
            "connect",
            "webhookTasks",
            "telemetry",
            "browserCookieImport",
            "previewTunnel",
            "worktreeLayoutCommands",
            "providers",
            "updates",
        ],
        "providers" => &["allowedDrivers", "instances"],
        "updates" => &["mode", "feedUrl", "allowNightly"],
        "instances" | "settings" => &[],
        "instance" => &["locked", "environment", "binaryPath", "launchArgs"],
        "setting" => &["value", "locked"],
        _ => return value.to_string(),
    };
    let mut pairs: Vec<_> = object(value).collect();
    pairs.sort_by_key(|(key, _)| fields.iter().position(|s| s == key));
    let fields = pairs
        .into_iter()
        .map(|(key, value)| {
            let child = match section {
                "instances" => "instance",
                "settings" => "setting",
                _ => key,
            };
            format!("{}:{}", json!(key), encode(child, value))
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{fields}}}")
}

impl Policy {
    fn identity(&self) -> Value {
        if self.document.is_null() {
            return Value::Null;
        }
        let digest = Sha256::digest(encode("policy", &self.document));
        json!({"source":self.path.to_string_lossy(), "organization":self.summary["organization"],
            "fingerprint":&format!("{digest:x}")[..12]})
    }
}

pub(crate) fn loaded() -> Result<Value> {
    Ok(current()?.identity())
}

/// Inspect the installed policy or validate a draft. Export only the summary
/// of limits: a feed URL or a provider's environment may contain credentials.
pub fn inspect(path: Option<&Path>) -> Result<Value> {
    let draft_policy;
    let policy = match path {
        Some(path) => {
            draft_policy = draft(path)?;
            &draft_policy
        }
        None => current()?,
    };
    Ok(json!({
        "managedPolicy":policy.identity(),
        "summary":policy.summary,
        "settings":policy.document.get("settings").cloned().unwrap_or_else(||json!({}))
    }))
}

pub fn manageable_settings() -> Value {
    let mut settings = SCHEMAS["defaults"].clone();
    for name in super::items(&SCHEMAS["noDefault"]).filter_map(Value::as_str) {
        // A missing default is different from a setting whose default is null.
        settings[name] = json!("(no default)");
    }
    settings
}

fn xml(text: &str) -> Result<String> {
    ensure!(text.chars().all(|c| matches!(c, '\t' | '\r' | '\n' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')),
        "The policy contains a character that XML cannot represent; deploy this policy as a file.");
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\r', "&#13;"))
}

// Templates can be generated on every OS. Only the macOS reader needs the
// binary plist decoder; this encoder accepts just JSON's plist-compatible subset.
fn plist(value: &Value, path: &str, out: &mut String) -> Result<()> {
    match value {
        Value::Null => {
            let name = path.strip_suffix(".value").unwrap_or(path);
            bail!(
                "{name} is null, which a configuration profile cannot hold; deploy this policy as a file."
            );
        }
        Value::String(text) => out.push_str(&format!("<string>{}</string>\n", xml(text)?)),
        Value::Number(n) => {
            let kind = if n.is_f64() { "real" } else { "integer" };
            out.push_str(&format!("<{kind}>{n}</{kind}>\n"));
        }
        Value::Bool(flag) => out.push_str(&format!("<{flag} />\n")),
        Value::Array(items) => {
            out.push_str("<array>\n");
            for (i, item) in items.iter().enumerate() {
                plist(item, &format!("{path}.{i}"), out)?;
            }
            out.push_str("</array>\n");
        }
        Value::Object(fields) => {
            out.push_str("<dict>\n");
            for (key, item) in fields {
                out.push_str(&format!("<key>{}</key>\n", xml(key)?));
                let field = if key == "settings" || key == "limits" {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                plist(item, &field, out)?;
            }
            out.push_str("</dict>\n");
        }
    }
    Ok(())
}

fn mobileconfig(mut document: Value) -> Result<String> {
    let payload = Uuid::new_v4().to_string();
    let org = document["organization"]
        .as_str()
        .context("Missing organization")?
        .to_owned();
    document["PayloadDisplayName"] = json!("T3 Code policy");
    document["PayloadIdentifier"] = json!(format!("com.t3tools.t3code.policy.{payload}"));
    document["PayloadType"] = json!("com.t3tools.t3code");
    document["PayloadUUID"] = json!(payload);
    document["PayloadVersion"] = json!(1);
    let config = json!({
        "PayloadContent":[document],
        "PayloadDescription":"Configures T3 Code for every user on this Mac.",
        "PayloadDisplayName":format!("T3 Code policy for {org}"),
        "PayloadIdentifier":"com.t3tools.t3code.policy",
        "PayloadOrganization":org,
        "PayloadScope":"System",
        "PayloadType":"Configuration",
        "PayloadUUID":Uuid::new_v4().to_string(),
        "PayloadVersion":1
    });
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
"#,
    );
    plist(&config, "", &mut out)?;
    out.push_str("</plist>\n");
    Ok(out)
}

/// Export installation templates only; never install a profile or change HKLM.
pub fn templates(dir: &Path, policy: Option<&Path>) -> Result<Vec<PathBuf>> {
    ensure!(
        !dir.as_os_str().to_string_lossy().trim().is_empty(),
        "The output directory cannot be empty."
    );
    let dir = expand(dir)?;
    let document = match policy {
        Some(file) => draft(file)?.document,
        None => json!({"schemaVersion":1,"organization":"Example Corp",
            "limits":{"maxRuntimeMode":"auto-accept-edits","clients":["desktop"],"telemetry":false}}),
    };
    let profile = mobileconfig(document)?;
    let mut paths = vec![];
    for (relative, content) in [
        (
            "windows/t3code.admx",
            include_str!("../../contracts/t3code.admx"),
        ),
        (
            "windows/en-US/t3code.adml",
            include_str!("../../contracts/t3code.adml"),
        ),
        ("macos/t3code.mobileconfig", &profile),
    ] {
        let path = dir.join(relative);
        let parent = path.parent().context("Invalid template directory")?;
        fs::create_dir_all(parent)?;
        // Replace, rather than truncate, an existing output. Keep the profile
        // private by default since it can contain a full policy document.
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(content.as_bytes())?;
        tmp.persist(&path)?;
        paths.push(path);
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_uses_compact_contract_order() {
        let raw = r#"{"schemaVersion":1,"organization":"Lab","settings":{"defaultRuntimeMode":{"value":"auto","locked":true}},"limits":{"maxRuntimeMode":"auto","clients":["desktop"],"telemetry":false}}"#;
        assert_eq!(encode("policy", &serde_json::from_str(raw).unwrap()), raw);
    }

    #[test]
    fn profile_preserves_numbers_and_escapes_text_but_not_nulls() -> Result<()> {
        let out = mobileconfig(
            json!({"organization":"R&D <연구실>","numbers":[-1,0.25],"note":"<tag>\r"}),
        )?;
        assert!(out.contains("R&amp;D &lt;연구실&gt;"));
        assert!(out.contains("<integer>-1</integer>"));
        assert!(out.contains("<real>0.25</real>"));
        assert!(out.contains("&lt;tag&gt;&#13;"));
        assert!(
            mobileconfig(
                json!({"organization":"Lab","settings":{"item":{"locked":true,"value":null}}})
            )
            .unwrap_err()
            .to_string()
            .contains("settings.item is null")
        );
        assert!(mobileconfig(json!({"organization":"Lab","note":"\u{0}"})).is_err());
        Ok(())
    }
}
