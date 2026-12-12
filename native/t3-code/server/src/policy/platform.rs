//! Machine policy has one source, not a priority chain. Only absence means
//! unmanaged. An unreadable source or two active sources stop startup.
use super::Policy;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, io::ErrorKind, path::Path};

#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(windows, test))]
mod windows;

#[cfg(target_os = "macos")]
const FILE: &str = "/Library/Application Support/T3Code/policy.json";
#[cfg(windows)]
const FILE: &str = r"C:\Program Files\T3Code\policy.json";
#[cfg(not(any(target_os = "macos", windows)))]
const FILE: &str = "/etc/t3code/policy.json";

fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    // A dangling link, directory or special file is not an absent policy.
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        other => other.context("the file cannot be checked")?,
    };
    ensure!(
        fs::metadata(path).is_ok_and(|m| m.is_file()),
        "the file cannot be read"
    );
    Ok(Some(fs::read(path).context("the file cannot be read")?))
}

// Match the upstream TrimmedNonEmptyString and CliArgsString codecs before
// validating the policy. In particular, do not trim a variable's value.
fn normalize(mut doc: Value) -> Result<Value> {
    fn space(c: char) -> bool {
        c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
    }
    fn trim(value: &mut Value) {
        if let Value::String(text) = value {
            *text = text.trim_matches(space).to_owned();
        }
    }
    for key in ["/organization", "/supportUrl", "/limits/updates/feedUrl"] {
        if let Some(value) = doc.pointer_mut(key) {
            trim(value);
        }
    }
    if let Some(Value::Array(drivers)) = doc.pointer_mut("/limits/providers/allowedDrivers") {
        drivers.iter_mut().for_each(trim);
    }
    if let Some(Value::Object(instances)) = doc.pointer_mut("/limits/providers/instances") {
        for (name, mut rule) in std::mem::take(instances) {
            if let Some(binary) = rule.get_mut("binaryPath") {
                trim(binary);
            }
            if let Some(Value::Array(entries)) = rule.get_mut("environment") {
                for key in entries.iter_mut().filter_map(|entry| entry.get_mut("name")) {
                    trim(key);
                }
            }
            if let Some(Value::String(args)) = rule.get_mut("launchArgs") {
                let raw = args.trim_start_matches(space);
                let trimmed = raw.trim_end_matches(space);
                let mut result = trimmed.to_owned();
                // Keep one trailing escaped space in a command argument.
                if trimmed.ends_with('\\')
                    && let Some(last) = raw[trimmed.len()..].chars().next()
                {
                    result.push(last);
                }
                *args = result;
            }
            ensure!(
                instances
                    .insert(name.trim_matches(space).to_owned(), rule)
                    .is_none(),
                "Repeated provider instance after trimming its name"
            );
        }
    }
    Ok(doc)
}

fn from_source(
    path: &Path,
    read: impl FnOnce() -> Result<Option<Value>>,
) -> Result<Option<Policy>> {
    read()
        .and_then(|doc| {
            doc.map(|doc| Policy::read(path.to_owned(), normalize(doc)?))
                .transpose()
        })
        .map_err(|error| {
            anyhow::anyhow!(
                "T3 Code cannot use the managed policy at {}: {error}",
                path.display()
            )
        })
}

pub(super) fn file(path: &Path) -> Result<Option<Policy>> {
    from_source(path, || {
        read_file(path)?
            .map(|bytes| {
                serde_json::from_slice(&bytes).map_err(|e| {
                    anyhow::anyhow!(
                        "it is not valid JSON (line {}, column {})",
                        e.line(),
                        e.column()
                    )
                })
            })
            .transpose()
    })
}

fn select(path: &Path, native: Option<Policy>) -> Result<Policy> {
    let file = file(path)?;
    if let Some(policy) = native {
        ensure!(
            file.is_none(),
            "T3 Code cannot use the managed policy at {}: a policy file at {} also exists; deploy the policy one way",
            policy.path.display(),
            path.display()
        );
        return Ok(policy);
    }
    Ok(file.unwrap_or_else(|| Policy {
        path: path.to_owned(),
        document: Value::Null,
        summary: Value::Null,
    }))
}

pub(super) fn load() -> Result<Policy> {
    // Excluded from release artifacts even when release debug assertions are enabled.
    #[cfg(all(debug_assertions, t3_dev_policy))]
    if let Some(path) = std::env::var_os("T3CODE_DEV_MANAGED_POLICY_PATH") {
        return select(Path::new(&path), None);
    }
    #[cfg(target_os = "macos")]
    let native = from_source(Path::new(macos::PROFILE), macos::read)?;
    #[cfg(windows)]
    let native = from_source(Path::new(windows::SOURCE), windows::read)?;
    #[cfg(not(any(target_os = "macos", windows)))]
    let native = None;
    select(Path::new(FILE), native)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_only_contract_strings_and_preserves_environment_values() -> Result<()> {
        let doc = normalize(json!({"schemaVersion":1,"organization":" \u{feff}Lab ",
        "supportUrl":" https://it.example/ ",
        "limits":{"updates":{"mode":"auto","feedUrl":" https://example.invalid/ "},
            "providers":{"allowedDrivers":[" codex "],"instances":{" codex ":{
                "locked":true, "binaryPath":" /test/application ",
                "launchArgs":"  -c fixture\\   ",
                "environment":[{"name":" FLAG ", "value":" spaced "}]
            }}}}}))?;
        assert_eq!(doc["organization"], "Lab");
        assert_eq!(doc["supportUrl"], "https://it.example/");
        assert_eq!(
            doc["limits"]["updates"]["feedUrl"],
            "https://example.invalid/"
        );
        let providers = &doc["limits"]["providers"];
        assert_eq!(providers["allowedDrivers"], json!(["codex"]));
        let rule = &providers["instances"]["codex"];
        assert_eq!(rule["binaryPath"], "/test/application");
        assert_eq!(rule["launchArgs"], "-c fixture\\ ");
        assert_eq!(
            rule["environment"][0],
            json!({"name":"FLAG","value":" spaced "})
        );
        assert!(
            normalize(json!({"limits":{"providers":{"instances":{" codex ":{}, "codex":{}}}}}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn only_missing_sources_are_unmanaged_and_two_sources_are_refused() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("policy.json");
        let doc = json!({"schemaVersion": 1, "organization": "Lab"});
        let native = || Policy::read("mdm".into(), doc.clone()).map(Some);
        assert!(select(&file, None)?.document.is_null());
        assert_eq!(select(&file, native()?)?.document, doc);
        fs::write(&file, doc.to_string())?;
        assert_eq!(select(&file, None)?.document, doc);
        assert!(
            select(&file, native()?)
                .err()
                .unwrap()
                .to_string()
                .contains("one way")
        );
        fs::write(&file, b"{")?;
        assert!(select(&file, None).is_err());
        assert!(select(dir.path(), None).is_err());
        #[cfg(unix)]
        {
            let dangling = dir.path().join("broken");
            std::os::unix::fs::symlink("missing", &dangling)?;
            assert!(select(&dangling, None).is_err());
        }
        Ok(())
    }
}
