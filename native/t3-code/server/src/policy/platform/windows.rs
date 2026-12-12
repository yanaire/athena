//! Read the 64-bit HKLM view directly. The pure conversion below also runs
//! on non-Windows CI from synthetic keys; no command shell or registry writes.
use crate::policy::{SCHEMAS, items};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

#[cfg(windows)]
pub(super) const SOURCE: &str = r"HKLM\SOFTWARE\Policies\T3Tools\T3Code";

#[derive(Debug)]
enum Data {
    Text(String),
    Dword(u32),
    Other,
}
impl Data {
    fn flag(&self, name: &str) -> Result<bool> {
        match self {
            Self::Dword(0) => Ok(false),
            Self::Dword(1) => Ok(true),
            _ => bail!("{name} must be a DWORD of 0 or 1"),
        }
    }
    fn text(&self, name: &str) -> Result<&str> {
        match self {
            Self::Text(value) => Ok(value),
            _ => bail!("{name} must be a string (REG_SZ)"),
        }
    }
}

#[derive(Default)]
struct Key {
    values: Vec<(String, Data)>,
    subkeys: Vec<String>,
}

#[cfg(windows)]
pub(super) fn read() -> Result<Option<Value>> {
    use winreg::{
        RegKey,
        enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_DWORD, REG_SZ},
    };
    fn read_key(name: &str) -> Result<Option<Key>> {
        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        let key = match root.open_subkey_with_flags(name, KEY_READ | KEY_WOW64_64KEY) {
            Err(error) if error.raw_os_error() == Some(2) => return Ok(None),
            result => result.context("the registry cannot be read")?,
        };
        let mut values = vec![];
        for pair in key.enum_values() {
            let (label, value) = pair.context("the registry value cannot be read")?;
            let bytes = value.bytes.as_ref();
            let data = match value.vtype {
                REG_SZ if bytes.len().is_multiple_of(2) => {
                    let units = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes)
                        .collect::<Vec<_>>();
                    Data::Text(
                        String::from_utf16(&units)?
                            .trim_end_matches('\0')
                            .to_owned(),
                    )
                }
                REG_DWORD if bytes.len() == 4 => Data::Dword(u32::from_le_bytes(bytes.try_into()?)),
                // REG_EXPAND_SZ must never be expanded in a user's environment.
                _ => Data::Other,
            };
            values.push((label, data));
        }
        let subkeys = key
            .enum_keys()
            .collect::<std::io::Result<_>>()
            .context("the registry subkeys cannot be read")?;
        Ok(Some(Key { values, subkeys }))
    }
    let path = SOURCE.trim_start_matches("HKLM\\");
    let Some(root) = read_key(path)? else {
        return Ok(None);
    };
    document(root, |name| read_key(&format!("{path}\\{name}")))
}

fn control<'a>(map: &'a Value, name: &str) -> Option<(&'a str, &'a Value)> {
    map.as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(k, v)| (k.as_str(), v))
}

fn choice(list: &str, name: String) -> String {
    let options = if list == "Clients" {
        &SCHEMAS["policy"]["properties"]["limits"]["properties"]["clients"]["items"]["enum"]
    } else {
        &SCHEMAS["drivers"]
    };
    items(options)
        .filter_map(Value::as_str)
        .chain((list == "AllowedDrivers").then_some("grok"))
        .find(|entry| entry.eq_ignore_ascii_case(&name))
        .map(str::to_owned)
        .unwrap_or(name)
}

fn document(root: Key, read: impl Fn(&str) -> Result<Option<Key>>) -> Result<Option<Value>> {
    if let Some((_, raw)) = root
        .values
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Policy"))
    {
        const BOTH: &str =
            "it holds both a Policy value and Group Policy settings; deploy the policy one way";
        ensure!(root.values.len() == 1, BOTH);
        for child in root.subkeys {
            if let Some(key) = read(&child)? {
                ensure!(key.values.is_empty() && key.subkeys.is_empty(), BOTH);
            }
        }
        return Ok(Some(
            serde_json::from_str(raw.text("Policy")?).context("Policy is not valid JSON")?,
        ));
    }
    let controls = &SCHEMAS["windows"];
    let mut disabled = Vec::new();
    let mut lists = std::collections::BTreeMap::new();
    for (name, data) in &root.values {
        if let Some((key, prefix)) = control(&controls["groups"], name) {
            if !data.flag(key)? {
                disabled.push(prefix);
            } else if controls["lists"].get(key).is_some() {
                lists.insert(key, vec![]);
            }
        }
    }
    let mut doc = json!({"schemaVersion": 1});
    let mut put = |path: &Value, value: Value| {
        if disabled.iter().any(|prefix| {
            path.as_array()
                .unwrap()
                .starts_with(prefix.as_array().unwrap())
        }) {
            return;
        }
        let mut cell = &mut doc;
        for key in items(path) {
            cell = &mut cell[key.as_str().expect("checked-in registry path")];
        }
        *cell = value;
    };
    for (name, data) in root.values {
        if control(&controls["groups"], &name).is_some() {
            continue;
        }
        let (key, field) = control(&controls["values"], &name)
            .with_context(|| format!("{name} is not a T3 Code policy value"))?;
        let value = match field["type"].as_str() {
            Some("boolean") => Value::Bool(data.flag(key)?),
            kind => {
                let raw = data.text(key)?;
                if raw.is_empty() {
                    continue;
                }
                if kind == Some("json") {
                    serde_json::from_str(raw).with_context(|| format!("{key} is not valid JSON"))?
                } else {
                    Value::String(raw.to_owned())
                }
            }
        };
        put(&field["path"], value);
    }
    for name in root.subkeys {
        let (key, _) = control(&controls["lists"], &name)
            .with_context(|| format!("{name} is not a T3 Code policy key"))?;
        let Some(child) = read(&name)? else { continue };
        if let Some(nested) = child.subkeys.first() {
            bail!("{name}\\{nested} is not a T3 Code policy key");
        }
        for (label, flag) in child.values {
            let list = lists.entry(key).or_default();
            if flag.flag(&format!("{name}\\{label}"))? {
                list.push(choice(key, label));
            }
        }
    }
    for (name, list) in lists {
        put(&controls["lists"][name], json!(list));
    }
    if doc == json!({"schemaVersion":1}) {
        return Ok(None);
    }
    ensure!(
        doc.get("organization").is_some(),
        "set the Organization policy whenever another T3 Code policy is set"
    );
    Ok(Some(doc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Policy;

    fn text(name: &str, value: &str) -> (String, Data) {
        (name.into(), Data::Text(value.into()))
    }
    fn flag(name: &str, value: u32) -> (String, Data) {
        (name.into(), Data::Dword(value))
    }
    fn key(values: Vec<(String, Data)>, subkeys: &[&str]) -> Key {
        Key {
            values,
            subkeys: subkeys.iter().map(|s| (*s).into()).collect(),
        }
    }
    fn org() -> (String, Data) {
        text("organization", "연구실")
    }

    #[test]
    fn only_one_registry_source_and_read_failures_propagate() -> Result<()> {
        let raw = json!({"organization":"연구실","schemaVersion":1});
        let policy = || text("pOlIcY", &raw.to_string());
        let root = || key(vec![policy()], &["Clients"]);
        assert_eq!(
            document(root(), |_| Ok(Some(Key::default())))?,
            Some(raw.clone())
        );
        assert!(document(root(), |_| bail!("denied")).is_err());
        assert!(document(root(), |_| Ok(Some(key(vec![flag("remote", 1)], &[])))).is_err());
        assert!(document(key(vec![policy(), org()], &[]), |_| Ok(None)).is_err());
        assert!(document(key(vec![("Policy".into(), Data::Other)], &[]), |_| Ok(None)).is_err());
        Ok(())
    }

    #[test]
    fn reads_template_controls_and_canonicalizes_case() -> Result<()> {
        let root = key(
            vec![
                org(),
                text("SupportUrl", ""),
                flag("Telemetry", 0),
                flag("Updates", 1),
                text("UpdatesMode", "off"),
                flag("AllowNightly", 0),
                flag("Clients", 1),
                flag("AllowedDrivers", 1),
                text(
                    "Settings",
                    r#"{"enableAgentBrowserAccess":{"locked":true,"value":false}}"#,
                ),
            ],
            &["clients", "AllowedDrivers"],
        );
        let doc = document(root, |name| {
            Ok(Some(key(
                match name {
                    "clients" => vec![
                        flag("DESKTOP", 1),
                        flag("LOCAL-BROWSER", 1),
                        flag("remote", 0),
                    ],
                    _ => vec![flag("CLAUDEAGENT", 1), flag("Codex", 1)],
                },
                &[],
            )))
        })?
        .unwrap();
        assert_eq!(
            doc,
            json!({"schemaVersion":1,"organization":"연구실",
            "limits":{"telemetry":false,"clients":["desktop","local-browser"],"updates":{"mode":"off","allowNightly":false},
                "providers":{"allowedDrivers":["claudeAgent","codex"]}},
            "settings":{"enableAgentBrowserAccess":{"locked":true,"value":false}}})
        );
        Policy::read("registry".into(), doc)?;
        Ok(())
    }

    #[test]
    fn disabled_groups_are_absent_but_empty_enforced_clients_are_invalid() -> Result<()> {
        let controls = key(
            vec![
                flag("Clients", 0),
                flag("AllowedDrivers", 0),
                flag("Updates", 0),
                flag("AllowNightly", 0),
                text("UpdatesMode", "off"),
            ],
            &["Clients", "AllowedDrivers"],
        );
        assert!(document(controls, |_| Ok(Some(key(vec![flag("desktop", 0)], &[]))))?.is_none());
        for label in ["desktop", "legacy"] {
            let root = key(vec![org(), flag("Clients", 1)], &["Clients"]);
            let doc = document(root, |_| {
                Ok(Some(key(
                    vec![flag(label, u32::from(label != "desktop"))],
                    &[],
                )))
            })?
            .unwrap();
            assert!(Policy::read("registry".into(), doc).is_err());
        }
        Ok(())
    }

    #[test]
    fn invalid_registry_values_and_unknown_controls_are_refused() {
        for root in [
            key(vec![org(), flag("Telemetry", 2)], &[]),
            key(vec![org(), text("MaxMode", "auto")], &[]),
            key(vec![org(), text("Settings", "{")], &[]),
            key(vec![org(), flag("Clients", 2)], &[]),
            key(vec![("Organization".into(), Data::Other)], &[]),
            key(vec![flag("Organization", 1)], &[]),
            key(vec![flag("Connect", 0)], &[]),
            key(vec![org()], &["Other"]),
            key(vec![org()], &["Clients"]),
        ] {
            assert!(document(root, |_| Ok(Some(key(vec![], &["Nested"])))).is_err());
        }
    }
}
