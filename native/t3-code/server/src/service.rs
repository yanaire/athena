//! Owner-only service lifecycle for the Rust host. It has its own service
//! identity and installation record, independent of the TypeScript host.
//! The web and WebSocket routers do not expose these operations.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};
mod manager;
mod run;
mod settings;
mod unit;
pub use run::launch;
use settings::Settings;
use unit::{Plan, Platform};

fn path_str(path: &Path) -> Result<&str> {
    path.to_str().context("Expected a UTF-8 service path")
}
fn mock(name: &str) -> Option<String> {
    if !cfg!(debug_assertions) || env::var_os("T3_TEST_SERVICE_BIN").is_none() {
        return None;
    }
    env::var(format!("T3_TEST_SERVICE_{name}")).ok()
}
fn read_small(path: &Path) -> Result<Option<String>> {
    ensure!(
        !path.is_symlink(),
        "Cannot manage a symbolic link at {}",
        path.display()
    );
    if !path.try_exists()? {
        return Ok(None);
    }
    let file = path.metadata()?;
    ensure!(
        file.is_file() && file.len() <= 1024 * 1024,
        "Unexpected file at {}",
        path.display()
    );
    Ok(Some(fs::read_to_string(path)?))
}
fn replace(path: &Path, data: Option<&str>) -> Result<()> {
    let parent = path.parent().context("No parent directory")?;
    ensure!(!path.is_symlink(), "Unexpected symbolic link");
    if let Some(data) = data {
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(data.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
    } else if path.try_exists()? {
        fs::remove_file(path)?;
    }
    Ok(())
}

struct Installation {
    plan: Plan,
    old: Option<Plan>,
    original: Option<String>,
    settings: Settings,
}
impl Installation {
    fn read(plan: Plan) -> Result<Self> {
        let original = read_small(&plan.unit())?;
        let old = original.as_deref().map(Plan::decode).transpose()?;
        let settings = Settings::open(&plan.profile)?;
        Ok(Self {
            plan,
            old,
            original,
            settings,
        })
    }
    fn status(&self) -> Result<Value> {
        let old = self.old.as_ref();
        let other = old.filter(|old| old.profile != self.plan.profile);
        let loaded = old.is_some() && manager::present(self.plan.platform).unwrap_or(false);
        let mut reply = json!({"supported":true,"installed":old.is_some(),"current":old==Some(&self.plan),
            "loaded":loaded,"installedVersion":old.map(|p|&p.version),"installedBaseDir":old.map(|p|&p.profile),
            "unitPath":self.plan.unit(),"logPath":self.plan.log(),"baseDir":self.plan.profile,
            "executable":self.plan.cli,"envPath":self.settings.path,
            "lan":self.settings.lan()?.is_some(),"port":self.settings.port()?});
        if let Some(installed) = other {
            reply["otherBaseDir"] = json!(installed.profile);
        }
        Ok(reply)
    }
    fn perform(&mut self, action: &str, input: &Value) -> Result<bool> {
        let plan = &self.plan;
        let installed = self.old.as_ref();
        if let Some(old) = installed {
            ensure!(
                plan.profile == old.profile,
                "Another profile owns the Rust service. Use --base-dir {} to manage that service.",
                old.profile.display()
            );
            ensure!(
                plan.platform == old.platform && plan.home == old.home,
                "The service owner has changed"
            );
        }
        let live = manager::present(plan.platform)?;
        if installed.is_none() && live {
            bail!("A service outside this installation already uses this name");
        }
        match action {
            "install" | "update" => {
                if action == "update" {
                    ensure!(installed.is_some(), "Run t3 service install first");
                }
                ensure!(
                    plan.server().is_file() && plan.cli.is_file(),
                    "Install both t3 and t3-server in the same directory first"
                );
                if let Some(old) = installed {
                    ensure!(
                        input["allowDowngrade"] == true
                            || semver::Version::parse(&old.version)?
                                <= semver::Version::parse(&plan.version)?,
                        "A newer service is installed. Use --allow-downgrade to replace it explicitly."
                    );
                }
                self.settings.change(input)?;
                crate::network::check_listener(self.settings.lan()?)?;
                if let Some(project) = self.settings.entries.get("T3CODE_SERVICE_PROJECT") {
                    ensure!(
                        Path::new(project).is_absolute() && Path::new(project).is_dir(),
                        "Service project not found"
                    );
                }
                if installed == Some(plan) && !self.settings.changed() {
                    if !live {
                        manager::start(plan, false, false)?;
                    }
                    return Ok(!live);
                }
                ensure!(!plan.log().is_symlink(), "Unexpected service log link");
                let unit = plan.render()?;
                let result = (|| -> Result<()> {
                    if self.settings.changed() {
                        replace(&self.settings.path, Some(&self.settings.data))?;
                    }
                    replace(&plan.unit(), Some(&unit))?;
                    manager::install(plan, live)
                })();
                if let Err(error) = result {
                    replace(&plan.unit(), self.original.as_deref())?;
                    if self.settings.changed() {
                        replace(&self.settings.path, self.settings.original.as_deref())?;
                    }
                    if let Some(old) = installed {
                        if live {
                            let _ = manager::install(
                                old,
                                manager::present(plan.platform).unwrap_or_default(),
                            );
                        }
                    } else {
                        let _ = manager::stop(
                            plan,
                            true,
                            manager::present(plan.platform).unwrap_or_default(),
                        );
                        let _ = manager::removed(plan);
                    }
                    return Err(error.context("Service setup failed. Restored the previous files."));
                }
                Ok(true)
            }
            "start" | "restart" => {
                crate::network::check_listener(self.settings.lan()?)?;
                let old = installed.context("Run t3 service install first")?;
                ensure!(!old.log().is_symlink(), "Unexpected service log link");
                manager::start(old, action == "restart", live)?;
                Ok(!live || action == "restart")
            }
            "stop" | "uninstall" => {
                let Some(old) = installed else {
                    return Ok(false);
                };
                let uninstall = action == "uninstall";
                manager::stop(old, uninstall, live)?;
                if uninstall {
                    replace(&plan.unit(), None)?;
                    manager::removed(old)?;
                }
                Ok(true)
            }
            _ => bail!("Unknown service command"),
        }
    }
}

fn control(profile: &Path, action: &str, input: &Value) -> Result<Value> {
    let status = action == "status";
    if !status {
        crate::server::prepare(profile)?;
    }
    let plan = Plan::current(profile)?;
    if status {
        return Installation::read(plan)?.status();
    }
    let dir = plan
        .unit()
        .parent()
        .context("Missing service directory")?
        .to_owned();
    fs::create_dir_all(&dir)?;
    let guard = dir.join(".t3-code-rust.lock");
    ensure!(!guard.is_symlink(), "Unexpected service lock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(guard)?;
    lock.try_lock()
        .context("Another service operation is in progress")?;
    let mut active = Installation::read(plan.clone())?;
    let changed = active.perform(action, input)?;
    let mut result = Installation::read(plan)?.status()?;
    result["changed"] = json!(changed);
    Ok(result)
}

/// Check the final route selection before prompting for OAuth or creating
/// service files. The service rechecks the saved settings on every start.
pub fn check_routes(profile: &Path, input: &Value) -> Result<()> {
    crate::policy::current()?;
    if input["connect"] == true {
        crate::policy::require("connect")?;
    }
    let mut settings = Settings::open(profile)?;
    settings.change(input)?;
    crate::network::check_listener(settings.lan()?)
}

pub async fn manage(profile: &Path, operation: &str, input: Value) -> Result<Value> {
    if matches!(operation, "install" | "update" | "start" | "restart") {
        check_routes(profile, &input)?;
    }
    let profile = profile.to_owned();
    let action = operation.to_owned();
    let current = crate::local::request(&profile, "host.service-state", json!({}))
        .await
        .ok();
    if operation != "status"
        && let Some(status) = &current
    {
        ensure!(
            status["service"] == true || matches!(operation, "uninstall" | "stop"),
            "The desktop or foreground server owns this profile. Close it before starting a service."
        );
        ensure!(
            status["service"] != true
                || status["idle"] == true
                || input["force"] == true
                || operation == "start",
            "Active turns or terminals would be interrupted. Wait until idle or pass --force."
        );
    }
    let mut reply =
        tokio::task::spawn_blocking(move || control(&profile, &action, &input)).await??;
    if operation == "status" {
        reply["running"] = json!(current.as_ref().is_some_and(|s| s["service"] == true));
        if let Some(data) = current {
            reply["owner"] = data["owner"].clone();
            reply["origin"] = data["origin"].clone();
        }
    }
    Ok(reply)
}
