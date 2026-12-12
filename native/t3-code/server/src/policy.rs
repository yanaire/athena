//! Administration policy is validated once, before starting a host. Overrides
//! are applied to live values, never written back as user preferences.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::LazyLock};
mod platform;
mod providers;
mod settings;
#[cfg(test)]
mod tests;
mod tools;
pub(crate) use providers::{
    apply_profile, check_driver, check_generators, driver_allowed, launch_args, launch_environment,
};
pub(crate) use tools::loaded;
pub use tools::{inspect, manageable_settings, templates, validate_startup};

static SCHEMAS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../contracts/policy.json"))
        .expect("Checked-in policy schemas")
});
static MACHINE: LazyLock<std::result::Result<Policy, String>> =
    LazyLock::new(|| platform::load().map_err(|e| e.to_string()));

pub(crate) struct Policy {
    pub path: PathBuf,
    pub document: Value,
    pub summary: Value,
}
fn s<'a>(data: &'a Value, key: &str) -> &'a str {
    data[key].as_str().unwrap_or("")
}
fn object(data: &Value) -> impl Iterator<Item = (&String, &Value)> {
    data.as_object().into_iter().flatten()
}
fn items(data: &Value) -> impl Iterator<Item = &Value> {
    data.as_array().into_iter().flatten()
}
fn validate(name: &str, data: &Value) -> Result<()> {
    let validator =
        jsonschema::validator_for(&SCHEMAS[name]).context("Invalid embedded policy schema")?;
    if let Err(error) = validator.validate(data) {
        // Schema errors normally include the offending value. Never print
        // values from machine policy, especially launch arguments or env.
        if let jsonschema::error::ValidationErrorKind::AdditionalProperties { unexpected } =
            error.kind()
            && let Some(key) = unexpected.first()
            && key.len() <= 128
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            bail!("Unknown {name} field at {}/{key}.", error.instance_path());
        }
        bail!(
            "Invalid {name} at {}. Check the types and remove unknown fields.",
            error.instance_path()
        );
    }
    Ok(())
}
fn url(raw: &Value, https: bool) -> Result<()> {
    if raw.is_null() {
        return Ok(());
    }
    let url = url::Url::parse(raw.as_str().unwrap_or_default()).context("Invalid policy URL")?;
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && (url.scheme() == "https" || !https && url.scheme() == "http"),
        "Invalid policy URL"
    );
    Ok(())
}
impl Policy {
    fn read(path: PathBuf, doc: Value) -> Result<Self> {
        validate("policy", &doc)?;
        let name = s(&doc, "organization").trim();
        ensure!(
            !name.is_empty() && !name.chars().any(char::is_control),
            "Invalid policy organization"
        );
        url(&doc["supportUrl"], false)?;
        let mut summary = json!({"organization":name,"lockedSettings":[]});
        if doc["supportUrl"].is_string() {
            summary["supportUrl"] = doc["supportUrl"].clone();
        }
        let mut limits = doc["limits"].clone();
        if limits.is_object() {
            if limits["updates"].is_object() {
                url(&limits["updates"]["feedUrl"], true)?;
                limits["updates"].as_object_mut().unwrap().remove("feedUrl");
            }
            if limits["clients"].is_array() && !items(&limits["clients"]).any(|v| v == "remote") {
                limits["connect"] = json!(false);
            }
            if let Some(data) = providers::validate_limits(&doc["limits"])? {
                limits["providers"] = data;
            } else {
                limits.as_object_mut().unwrap().remove("providers");
            }
            if limits["connect"] == true {
                limits.as_object_mut().unwrap().remove("connect");
            }
            summary["limits"] = limits;
        }
        let mut result = Self {
            path,
            document: doc,
            summary,
        };
        result.validate_settings()?;
        Ok(result)
    }
    pub fn denied(&self, capability: &str) -> String {
        let action = match capability {
            "connect" => "T3 Connect",
            "desktop" => "the desktop app",
            "local-browser" => "browsers on this machine",
            "remote" => "remote clients",
            "webhookTasks" => "webhook tasks",
            "previewTunnel" => "preview tunnels",
            "worktreeLayoutCommands" => "project worktree layout commands",
            "browserCookieImport" => "importing browser cookies",
            other => other,
        };
        format!(
            "{}'s policy does not allow {action}.",
            s(&self.summary, "organization")
        )
    }
    pub fn allows(&self, key: &str) -> bool {
        self.summary["limits"][key] != false
    }
    fn client(&self, kind: &str) -> bool {
        let allowed = &self.summary["limits"]["clients"];
        !allowed.is_array() || items(allowed).any(|v| v == kind)
    }
    fn mode(&self, mode: &str) -> bool {
        let Some(max) = self.summary["limits"]["maxRuntimeMode"].as_str() else {
            return true;
        };
        let level = |key: &str| {
            [
                "approval-required",
                "auto-accept-edits",
                "auto",
                "full-access",
            ]
            .iter()
            .position(|v| *v == key)
        };
        level(mode).zip(level(max)).is_some_and(|(a, b)| a <= b)
    }
}
pub(crate) fn current() -> Result<&'static Policy> {
    MACHINE
        .as_ref()
        .map_err(|error| anyhow::anyhow!("Invalid managed policy. {error}"))
}
pub(crate) fn active() -> Option<&'static Policy> {
    current().ok().filter(|p| p.document.is_object())
}
pub(crate) fn allowed(key: &str) -> bool {
    current().is_ok_and(|p| p.allows(key))
}
pub(crate) fn require(key: &str) -> Result<()> {
    let policy = current()?;
    ensure!(policy.allows(key), policy.denied(key));
    Ok(())
}
pub(crate) fn client(kind: &str) -> bool {
    current().is_ok_and(|p| p.client(kind))
}
pub fn check_connect() -> Result<()> {
    require("connect")
}
pub fn check_client(kind: &str) -> Result<()> {
    let policy = current()?;
    ensure!(policy.client(kind), policy.denied(kind));
    Ok(())
}
pub(crate) fn mode_allowed(mode: &str) -> bool {
    current().is_ok_and(|p| p.mode(mode))
}
pub(crate) fn check_mode(mode: &str) -> Result<()> {
    let policy = current()?;
    ensure!(policy.mode(mode), policy.denied(mode));
    Ok(())
}
pub(crate) fn apply(settings: &mut Value) -> Result<()> {
    let policy = current()?;
    if policy.document.is_object() {
        policy.apply_settings(settings)?;
        providers::apply_limits(policy, settings)?;
    }
    Ok(())
}
pub(crate) fn changes(before: &Value, after: &mut Value, patch: &Value) -> Result<()> {
    let policy = current()?;
    if policy.document.is_object() {
        policy.check_changes(before, after, patch)?;
        providers::check_changes(policy, before, after)?;
    }
    Ok(())
}

/// The upstream stable CLI track is called "latest" by this host. A
/// prerelease version must not be admitted by relabelling it as latest.
pub(crate) fn check_update(channel: Option<&str>, version: Option<&str>) -> Result<()> {
    let policy = current()?;
    let updates = &policy.document["limits"]["updates"];
    ensure!(updates["mode"] != "off", policy.denied("T3 Code updates"));
    let stable = channel.is_none_or(|c| matches!(c, "stable" | "latest"))
        && version.is_none_or(|s| semver::Version::parse(s).is_ok_and(|v| v.pre.is_empty()));
    ensure!(
        updates["allowNightly"] != false || stable,
        policy.denied("prerelease updates")
    );
    Ok(())
}
pub(crate) fn feed() -> Option<&'static str> {
    active()?.document["limits"]["updates"]["feedUrl"].as_str()
}
