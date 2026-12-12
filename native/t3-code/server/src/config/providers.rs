//! Provider instances retain independent CLI configuration, native session
//! IDs and model selections. No provider package is imported at runtime.
use super::*;
use crate::{db, required};
use anyhow::{Context, bail, ensure};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

const BUILTINS: &[(&str, &str, &str)] = &[
    ("codex", "Codex", "codex"),
    ("claudeAgent", "Claude Code", "claude"),
    ("cursor", "Grok Build", "agent"),
    ("opencode", "OpenCode", "opencode"),
    ("antigravity", "Antigravity", "agy"),
    ("kiro", "Kiro", "kiro-cli"),
    ("pi", "Pi", "pi"),
    ("muse", "Muse Code", "muse"),
    ("fx", "fx", "fx"),
];

pub(crate) fn built_in(name: &str) -> bool {
    BUILTINS.iter().any(|(id, _, _)| *id == name)
}

fn cli(driver: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|(key, _, _)| *key == driver)
        .map(|(_, _, exe)| *exe)
}

pub(crate) fn driver(settings: &Value, instance: &str) -> Result<String> {
    let custom = &settings["providerInstances"][instance];
    let key = custom["driver"].as_str().unwrap_or(instance);
    crate::policy::check_driver(key)?;
    ensure!(
        built_in(key) || matches!(key, "acp" | "acpRegistry"),
        "Unknown provider driver"
    );
    ensure!(
        custom["enabled"] != false && settings["providers"][key]["enabled"] != false,
        "Provider disabled in settings"
    );
    Ok(key.to_owned())
}

pub(crate) fn stored(tx: &Connection) -> Result<Value> {
    db::Database::settings_from(tx)
}

pub(crate) fn config(settings: &Value, instance: &str) -> Value {
    let entry = &settings["providerInstances"][instance];
    let key = entry["driver"].as_str().unwrap_or(instance);
    let mut out = settings["providers"][key].clone();
    if !out.is_object() {
        out = json!({});
    }
    if let Some(overrides) = entry["config"].as_object() {
        out.as_object_mut().unwrap().extend(overrides.clone());
    }
    if entry["environment"].is_array() {
        out["environment"] = entry["environment"].clone();
    }
    crate::policy::apply_profile(key, &mut out);
    out
}

pub(crate) fn runtime(state: &std::path::Path, settings: &Value, instance: &str) -> Value {
    let mut profile = config(settings, instance);
    let driver = settings["providerInstances"][instance]["driver"]
        .as_str()
        .unwrap_or(instance);
    if driver == "acpRegistry" {
        crate::setup::acp::runtime(state, &mut profile);
        profile["_instanceId"] = json!(instance);
        return profile;
    }
    if driver == "codex" && profile["setupMode"] == "managed" {
        crate::setup::chatgpt::broker::runtime(state, instance, &mut profile);
        return profile;
    }
    if !crate::setup::install::custom(&profile)
        && let Some((_, exe)) = crate::setup::install::current(state, driver)
    {
        profile["binaryPath"] = json!(exe);
    }
    profile
}

pub(crate) fn binary(driver: &str, config: &Value) -> Option<PathBuf> {
    let name = config["commandPath"]
        .as_str()
        .filter(|p| !p.trim().is_empty())
        .or(config["binaryPath"].as_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .or_else(|| cli(driver))?;
    let path = if let Some(home) = name.strip_prefix("~/") {
        env::home_dir()?.join(home)
    } else {
        PathBuf::from(name)
    };
    if path.is_absolute() {
        return path.is_file().then_some(path);
    }
    if path.components().count() != 1 || name.starts_with('-') {
        return None;
    }
    executable(name).or_else(|| {
        if driver == "cursor" && name == "agent" {
            executable("cursor-agent")
        } else {
            None
        }
    })
}

fn models(driver: &str, config: &Value, discovered: Option<&Value>) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    let mut push = |item: &Value, custom: bool| {
        let Some(slug) = item
            .as_str()
            .or(item["slug"].as_str())
            .or(item["id"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 512)
        else {
            return;
        };
        if !seen.insert(slug.to_owned()) {
            return;
        }
        let label = item["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(slug);
        out.push(json!({"slug":slug,"name":label,"isCustom":custom,"capabilities":null}));
    };
    for item in config["customModels"].as_array().into_iter().flatten() {
        push(item, true);
    }
    if let Some(entry) = config.get("model") {
        push(entry, true);
    }
    for item in discovered.and_then(Value::as_array).into_iter().flatten() {
        push(item, false);
    }
    for item in WIRE["models"][driver].as_array().into_iter().flatten() {
        push(item, false);
    }
    if out.is_empty() {
        let fallback = if driver == "cursor" {
            "auto"
        } else {
            "default"
        };
        out.push(
            json!({"slug":fallback,"name":"Provider default","isCustom":false,"capabilities":null}),
        );
    }
    out
}

pub(crate) fn modes(driver: &str) -> &'static [&'static str] {
    let supported: &'static [&'static str] = match driver {
        "codex" | "claudeAgent" => &[
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ],
        "fx" | "muse" => &["approval-required", "auto", "full-access"],
        "antigravity" => &[
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ],
        "cursor" => &["approval-required", "auto-accept-edits", "full-access"],
        "pi" => &["approval-required", "full-access"],
        _ => &["approval-required", "full-access"],
    };
    if !crate::policy::driver_allowed(driver) {
        return &[];
    }
    &supported[..supported
        .iter()
        .take_while(|mode| crate::policy::mode_allowed(mode))
        .count()]
}

pub(crate) fn valid_name(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.to_ascii_uppercase().starts_with("T3CODE_")
}

pub(crate) fn environment(
    driver: &str,
    profile: &Value,
    command: &mut std::process::Command,
) -> Result<()> {
    crate::policy::check_driver(driver)?;
    if crate::policy::active().is_some() {
        for (key, _) in env::vars_os() {
            if key.eq_ignore_ascii_case("T3CODE_CODEX_LAUNCH_ARGS") {
                command.env_remove(&key);
            }
        }
    }
    if driver == "codex" && profile["setupMode"] == "managed" {
        crate::setup::chatgpt::broker::isolate(command);
    }
    if let Some(dir) = profile["homePath"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let base = if let Some(rest) = dir.strip_prefix("~/") {
            env::home_dir()
                .context("Home directory missing")?
                .join(rest)
        } else {
            PathBuf::from(dir)
        };
        ensure!(base.is_absolute(), "Provider home must be absolute");
        let key = match driver {
            "codex" => "CODEX_HOME",
            "claudeAgent" => "CLAUDE_CONFIG_DIR",
            "pi" => "PI_CODING_AGENT_DIR",
            "opencode" => "OPENCODE_CONFIG_DIR",
            "muse" => "MUSE_HOME",
            _ => bail!("Select a provider-specific home variable"),
        };
        command.env(key, base);
    }
    let env = crate::policy::launch_environment(driver, profile);
    for item in env
        .as_ref()
        .or_else(|| profile["environment"].as_array())
        .into_iter()
        .flatten()
    {
        let name = required(item, "name")?;
        ensure!(valid_name(name), "Invalid environment variable name");
        if item["secret"].is_object() {
            let key = required(&item["secret"], "reference")?;
            ensure!(
                item["secret"]["provider"] == "env" && valid_name(key),
                "Invalid environment reference"
            );
            command.env(
                name,
                env::var_os(key)
                    .with_context(|| format!("Missing environment reference for {name}"))?,
            );
        } else if let Some(value) = item["value"].as_str() {
            command.env(name, value);
        }
    }
    Ok(())
}

pub(crate) fn validate_instance_id(instance: &str) -> Result<()> {
    ensure!(
        instance.len() <= 64
            && instance.starts_with(|c: char| c.is_ascii_alphabetic())
            && instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "Invalid provider instance ID"
    );
    Ok(())
}

pub(crate) fn validate_instance(instance: &str, entry: &Value) -> Result<()> {
    validate_instance_id(instance)?;
    let key = required(entry, "driver")?;
    ensure!(
        built_in(key) || matches!(key, "acp" | "acpRegistry"),
        "Unknown provider"
    );
    ensure!(
        !built_in(instance) || instance == key,
        "Built-in provider ID already reserved"
    );
    let config = &entry["config"];
    for binary in ["binaryPath", "commandPath"]
        .into_iter()
        .filter_map(|k| config[k].as_str())
    {
        ensure!(
            binary.len() <= 4096 && !binary.contains('\0') && !binary.starts_with('-'),
            "Invalid provider binary path"
        );
    }
    for args in ["commandArgs", "args"]
        .into_iter()
        .filter_map(|k| config[k].as_array())
    {
        ensure!(
            args.len() <= 64
                && args.iter().all(|a| a
                    .as_str()
                    .is_some_and(|s| s.len() <= 4096 && !s.contains('\0'))),
            "Invalid launch arguments"
        );
    }
    ensure!(
        config.get("environment").is_none(),
        "Set environment on the provider instance"
    );
    for item in entry["environment"].as_array().into_iter().flatten() {
        let name = required(item, "name")?;
        ensure!(valid_name(name), "Invalid environment variable name");
        // Credentials inherited from the host or referenced indirectly never
        // pass through a settings response or a provider log.
        if item["sensitive"] == true
            || ["KEY", "TOKEN", "PASSWORD", "SECRET", "CREDENTIAL"]
                .iter()
                .any(|s| name.to_uppercase().contains(s))
        {
            ensure!(
                item["value"].as_str().is_none_or(str::is_empty) && item["secret"].is_object(),
                "Use a secret reference or configure the credential in the CLI environment"
            );
        }
        if item["secret"].is_object() {
            let reference = required(&item["secret"], "reference")?;
            ensure!(
                item["secret"]["provider"] == "env" && valid_name(reference),
                "Use a host environment reference"
            );
        }
    }
    ensure!(
        entry.to_string().len() <= 256 * 1024,
        "Provider configuration too large"
    );
    Ok(())
}

impl Host {
    pub(crate) fn providers(&self) -> Result<Vec<Value>> {
        let settings = self.database.settings()?;
        let mut labels = BTreeMap::new();
        let mut ids = Vec::new();
        for (key, title, _) in BUILTINS {
            labels.insert(*key, *title);
            ids.push(*key);
        }
        if let Some(entries) = settings["providerInstances"].as_object() {
            for id in entries.keys() {
                if !ids.contains(&id.as_str()) {
                    ids.push(id);
                }
            }
        }
        let mut entries = Vec::new();
        for instance in ids {
            let custom = &settings["providerInstances"][instance];
            let key = custom["driver"].as_str().unwrap_or(instance);
            let display = custom["displayName"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| labels.get(key).copied())
                .unwrap_or(instance);
            let custom_path = crate::setup::install::custom(&config(&settings, instance));
            let profile = runtime(&self.state, &settings, instance);
            let managed = crate::setup::install::current(&self.state, key).filter(|_| !custom_path);
            let permitted = crate::policy::driver_allowed(key);
            let installable = permitted && crate::setup::can_install(key) && !custom_path;
            let installed = binary(key, &profile).is_some();
            let enabled = driver(&settings, instance).is_ok();
            let discovered = self.database.record("model-catalog", instance)?;
            let t3_owned = key == "codex" && profile["setupMode"] == "managed";
            let auth = if t3_owned {
                crate::setup::chatgpt::status(self, instance)?
            } else {
                self.database
                    .record("provider-auth", &crate::setup::identity(key, &profile))?
                    .unwrap_or_else(|| json!({"status":"unknown"}))
            };
            let mut item = json!({"instanceId":instance,"driver":key,"displayName":display,
                "enabled":enabled,"installed":installed,"version":managed.as_ref().map(|(v,_)|v),
                "status":if !enabled{"disabled"}else if installed{"ready"}else{"error"},"auth":auth,
                "checkedAt":now(),"models":if installed{models(key,&profile,discovered.as_ref())}else{vec![]},
                "setup":{"canInstall":installable,"canAuthenticate":enabled&&(installed||t3_owned)&&crate::setup::can_login(key)},"supportsConversationRollback":false,
                "supportedRuntimeModes":modes(key)});
            if enabled && installed {
                crate::setup::operations::snapshot(self, &settings, instance, &mut item)?;
            }
            if installable {
                item["versionAdvisory"] = json!({"status":"unknown","currentVersion":item["version"],"latestVersion":null,"updateCommand":null,
                    "canUpdate":true,"canInstallVersion":key!="antigravity","checkedAt":null,"message":null});
            }
            if let Some(color) = custom.get("accentColor") {
                item["accentColor"] = color.clone();
            }
            if key == "pi" {
                item["message"] =
                    json!("Pi uses no tools or extensions in the supervised and plan modes.");
            }
            if !installed {
                item["message"] = json!(format!(
                    "Install {display} and set its executable path ({}).",
                    cli(key).unwrap_or("ACP")
                ));
            }
            if !permitted {
                item["message"] =
                    json!(crate::policy::current()?.denied(&format!("the {display} provider")));
                item["models"] = json!([]);
            }
            entries.push(item);
        }
        Ok(entries)
    }

    pub(crate) fn update_config(&self, input: &Value) -> Result<Value> {
        let _guard = self
            .config_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("Configuration unavailable"))?;
        let mut patch = input["patch"].clone();
        if patch.is_null() {
            patch = json!({});
        }
        ensure!(patch.is_object(), "Missing settings patch");
        let mutation = &input["providerInstanceMutation"];
        if mutation.is_object() {
            let id = required(mutation, "instanceId")?;
            let mut instances = self.database.settings()?["providerInstances"].clone();
            if !instances.is_object() {
                instances = json!({});
            }
            let map = instances.as_object_mut().unwrap();
            match required(mutation, "operation")? {
                "remove" => {
                    map.remove(id).context("Provider instance not found")?;
                }
                operation @ ("create" | "upsert") => {
                    if operation == "create" {
                        ensure!(
                            !map.contains_key(id) && !built_in(id),
                            "Provider instance already exists"
                        );
                    }
                    let entry = &mutation["instance"];
                    validate_instance(id, entry)?;
                    map.insert(id.to_owned(), entry.clone());
                }
                _ => bail!("Invalid provider operation"),
            }
            patch["providerInstances"] = instances;
        }
        if let Some(instances) = patch["providerInstances"].as_object() {
            ensure!(instances.len() <= 128, "Too many provider instances");
            for (id, entry) in instances {
                validate_instance(id, entry)?;
            }
        }
        if let Some(p) = patch["providers"].as_object() {
            for (id, config) in p {
                ensure!(built_in(id), "Unknown built-in provider");
                validate_instance(id, &json!({"driver":id,"config":config}))?;
            }
        }
        self.database.update_settings(self, &patch, None)
    }
}

pub(crate) fn default_model(driver: &str) -> String {
    models(driver, &Value::Null, None)[0]["slug"]
        .as_str()
        .unwrap_or("default")
        .to_owned()
}

pub fn selection() -> Value {
    let key = BUILTINS
        .iter()
        .find(|(key, _, _)| {
            binary(key, &Value::Null).is_some() && modes(key).contains(&"approval-required")
        })
        .map(|v| v.0)
        .or_else(|| {
            BUILTINS
                .iter()
                .find(|(key, _, _)| crate::policy::driver_allowed(key))
                .map(|v| v.0)
        })
        .or_else(|| {
            crate::policy::active()?.summary["limits"]["providers"]["allowedDrivers"][0].as_str()
        })
        .unwrap_or("codex");
    json!({"instanceId":key,"model":models(key,&Value::Null,None)[0]["slug"]})
}
