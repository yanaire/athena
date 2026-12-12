//! Stage, verify, then publish one pointer per driver. Only versions created
//! inside this profile can be removed. User CLI installations are read-only.
use super::*;
use crate::archive;
use std::{fs, io::Write, path::Path, process::Command};

#[derive(Default)]
pub(super) struct Installations {
    active: HashMap<String, Operation>,
    queue: VecDeque<Download>,
}
struct Operation {
    snapshot: Value,
    stop: Option<CancellationToken>,
}
pub(super) struct Download {
    driver: String,
    op: String,
    version: Option<String>,
    stop: CancellationToken,
}

fn root(state: &Path, driver: &str) -> Result<PathBuf> {
    ensure!(
        releases::available(driver),
        "This driver has no managed release"
    );
    let path = state.join("managed").join(driver);
    ensure!(
        !path.is_symlink() && !state.join("managed").is_symlink(),
        "Invalid release directory"
    );
    Ok(path)
}
fn executable(driver: &str) -> PathBuf {
    let name = match driver {
        "codex" => "bin/codex",
        "claudeAgent" => "claude",
        "antigravity" if cfg!(windows) => "agy",
        _ => "antigravity",
    };
    PathBuf::from(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn record(state: &Path, driver: &str) -> Result<(String, PathBuf)> {
    let base = root(state, driver)?;
    let path = base.join("active.json");
    ensure!(
        path.symlink_metadata()?.is_file() && path.metadata()?.len() <= 4096,
        "Invalid release metadata"
    );
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    let uuid = uuid::Uuid::parse_str(required(&data, "directory")?)?;
    let dir = base.join(uuid.to_string());
    ensure!(
        dir.symlink_metadata()?.is_dir() && !dir.join("bin").is_symlink(),
        "Invalid release directory"
    );
    let version = releases::validate(required(&data, "version")?)?;
    Ok((version.to_owned(), dir))
}

pub(crate) fn current(state: &Path, driver: &str) -> Option<(String, PathBuf)> {
    let (version, path) = record(state, driver).ok()?;
    let file = path.join(executable(driver));
    file.symlink_metadata()
        .ok()?
        .is_file()
        .then_some((version, file))
}

pub(crate) fn custom(profile: &Value) -> bool {
    ["commandPath", "binaryPath"]
        .iter()
        .any(|k| profile[k].as_str().is_some_and(|p| !p.trim().is_empty()))
}

fn idle(state: &Path, driver: &str, profile: &Value) -> Value {
    let installed = current(state, driver).filter(|_| !custom(profile));
    let (version, path, source) = if let Some((v, executable)) = installed {
        (Some(v), Some(executable), Some("managed"))
    } else if let Some(path) = providers::binary(driver, profile) {
        (None, Some(path), Some("local"))
    } else {
        (None, None, None)
    };
    json!({"driver":driver,"operationId":null,"phase":"idle","downloadedBytes":0,"totalBytes":null,"version":null,
        "installedVersion":version,"executablePath":path,"source":source,"canRemove":source==Some("managed"),"message":null})
}

fn publish(base: &Path, stage: &Path, version: &str, op: &str) -> Result<()> {
    uuid::Uuid::parse_str(op)?;
    releases::validate(version)?;
    let mut file = tempfile::NamedTempFile::new_in(base)?;
    file.write_all(&serde_json::to_vec(
        &json!({"directory":op,"version":version}),
    )?)?;
    file.as_file().sync_all()?;
    let target = base.join(op);
    fs::rename(stage, &target)?;
    if let Err(error) = file.persist(base.join("active.json")) {
        let _ = fs::remove_dir_all(target);
        return Err(error.into());
    }
    Ok(())
}

fn remove(state: &Path, driver: &str) -> Result<()> {
    let base = root(state, driver)?;
    let (_, dir) = record(state, driver).context("No managed installation to remove")?;
    fs::remove_dir_all(dir)?;
    fs::remove_file(base.join("active.json"))?;
    Ok(())
}

impl Host {
    pub(super) fn install_request(
        &self,
        method: &str,
        input: &Value,
        driver: &str,
        profile: &Value,
    ) -> Result<Value> {
        let mut data = self
            .setup
            .install
            .lock()
            .map_err(|_| anyhow::anyhow!("Installation service unavailable"))?;
        let old = data.active.get_mut(driver);
        match method {
            "provider.install.subscribe" => {
                let mut status = idle(&self.state, driver, profile);
                if let Some(entry) = old.filter(|_| !custom(profile)) {
                    for key in [
                        "phase",
                        "operationId",
                        "version",
                        "downloadedBytes",
                        "totalBytes",
                        "message",
                    ] {
                        status[key] = entry.snapshot[key].clone();
                    }
                }
                return Ok(status);
            }
            "provider.install.cancel" => {
                let row = old.context("Missing installation")?;
                ensure!(
                    row.snapshot["operationId"] == required(input, "operationId")?,
                    "Stale installation"
                );
                if let Some(stop) = &row.stop {
                    stop.cancel();
                }
                return Ok(row.snapshot.clone());
            }
            _ => {}
        }
        ensure!(
            old.is_none_or(|e| e.stop.is_none()),
            "This provider is already being installed"
        );
        ensure!(
            releases::available(driver) && !custom(profile),
            "Choose a built-in provider with no custom executable"
        );
        if method == "provider.install.remove" {
            remove(&self.state, driver)?;
            data.active.remove(driver);
            self.setup.signal();
            self.database.config_changes.send_modify(|n| *n += 1);
            return Ok(idle(&self.state, driver, profile));
        }
        ensure!(
            method == "provider.install.start" || method == "server.updateProvider",
            "Unknown installation operation"
        );
        let version = input["targetVersion"]
            .as_str()
            .map(releases::validate)
            .transpose()?
            .map(String::from);
        let mut snapshot = idle(&self.state, driver, profile);
        let op = id();
        snapshot["operationId"] = json!(op);
        snapshot["phase"] = json!("downloading");
        snapshot["version"] = json!(version);
        let stop = self.shutdown.child_token();
        data.active.insert(
            driver.into(),
            Operation {
                snapshot: snapshot.clone(),
                stop: Some(stop.clone()),
            },
        );
        data.queue.push_back(Download {
            op,
            driver: driver.into(),
            version,
            stop,
        });
        self.setup.signal();
        self.setup.notify.notify_one();
        Ok(snapshot)
    }
}

pub(super) fn drain(host: &Shared, active: &mut JoinSet<()>) {
    if let Ok(mut data) = host.setup.install.lock() {
        for task in data.queue.drain(..) {
            active.spawn(task.run(host.clone()));
        }
    }
}

fn unpack(
    source: &Path,
    runtime: &Path,
    driver: &str,
    version: &str,
    target: &str,
    stop: &CancellationToken,
) -> Result<()> {
    fs::create_dir(runtime)?;
    let path = runtime.join(executable(driver));
    if driver == "claudeAgent" || driver == "antigravity" && cfg!(windows) {
        fs::rename(source, &path)?;
    } else {
        archive::tar_gz(runtime, fs::File::open(source)?, stop)?;
    }
    archive::executable(&path)?;
    if driver == "codex" {
        let metadata = runtime.join("codex-package.json");
        ensure!(
            metadata.metadata()?.len() < 65536,
            "Invalid package manifest"
        );
        let manifest: Value = serde_json::from_slice(&fs::read(metadata)?)?;
        ensure!(
            manifest["layoutVersion"] == 1
                && manifest["target"] == target
                && manifest["version"] == version
                && manifest["entrypoint"] == format!("bin/codex{}", std::env::consts::EXE_SUFFIX),
            "Codex package metadata mismatch"
        );
        for extra in ["bin/codex-code-mode-host", "codex-path/rg"] {
            archive::executable(&runtime.join(format!("{extra}{}", std::env::consts::EXE_SUFFIX)))?;
        }
    }
    Ok(())
}

fn verify(exe: &Path, version: &str, stop: &CancellationToken) -> Result<()> {
    let mut command = Command::new(exe);
    command
        .arg("--version")
        .current_dir(exe.parent().unwrap())
        .env("DISABLE_AUTOUPDATER", "1")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    let bytes = crate::process::controlled(
        &mut command,
        &[],
        &[0],
        20,
        65536,
        "Version verification",
        Some(stop),
    )?;
    ensure!(
        std::str::from_utf8(&bytes)?
            .split_whitespace()
            .any(|s| s.trim_start_matches('v') == version),
        "Unexpected installed version"
    );
    Ok(())
}

impl Download {
    fn update(&self, host: &Host, work: impl FnOnce(&mut Value)) -> Result<()> {
        let mut data = host
            .setup
            .install
            .lock()
            .map_err(|_| anyhow::anyhow!("Installation service unavailable"))?;
        let row = data
            .active
            .get_mut(&self.driver)
            .filter(|e| e.snapshot["operationId"] == self.op)
            .context("Stale installation")?;
        ensure!(!self.stop.is_cancelled(), "Installation cancelled");
        work(&mut row.snapshot);
        host.setup.signal();
        Ok(())
    }
    async fn stage(&self, host: &Host, folder: &Path) -> Result<String> {
        let client = archive::http()?;
        let source = folder.join("package");
        let release = tokio::select! {
            _=self.stop.cancelled()=>bail!("Cancelled"),
            result=releases::find(&client,&self.driver,self.version.as_deref())=>result?,
        };
        self.update(host, |s| s["version"] = json!(release.version))?;
        tokio::select! {
            _=self.stop.cancelled()=>bail!("Cancelled"),
            result=archive::download(&client,&release.url,&source,Some(&release.sum),release.bytes,|count,total|{
                self.update(host,|s|{s["downloadedBytes"]=json!(count);s["totalBytes"]=json!(total);})
            })=>result?,
        };
        self.update(host, |s| s["phase"] = json!("extracting"))?;
        let runtime = folder.join("runtime");
        let exe = runtime.join(executable(&self.driver));
        let (driver, version, stop) = (
            self.driver.clone(),
            release.version.clone(),
            self.stop.clone(),
        );
        tokio::task::spawn_blocking(move || {
            unpack(&source, &runtime, &driver, &version, &release.target, &stop)
        })
        .await??;
        self.update(host, |s| s["phase"] = json!("verifying"))?;
        let (version, stop) = (release.version.clone(), self.stop.clone());
        tokio::task::spawn_blocking(move || verify(&exe, &version, &stop)).await??;
        Ok(release.version)
    }

    async fn run(self, host: Shared) {
        let result = async {
            let base = root(&host.state, &self.driver)?;
            fs::create_dir_all(&base)?;
            let folder = tempfile::Builder::new()
                .prefix("staging-")
                .tempdir_in(&base)?;
            let version = self.stage(&host, folder.path()).await?;
            let mut data = host
                .setup
                .install
                .lock()
                .map_err(|_| anyhow::anyhow!("Installation service unavailable"))?;
            let row = data
                .active
                .get_mut(&self.driver)
                .filter(|e| e.snapshot["operationId"] == self.op)
                .context("Stale installation")?;
            ensure!(!self.stop.is_cancelled(), "Cancelled");
            publish(&base, &folder.path().join("runtime"), &version, &self.op)?;
            row.snapshot["phase"] = json!("succeeded");
            row.stop = None;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if result.is_err()
            && let Ok(mut data) = host.setup.install.lock()
            && let Some(row) = data
                .active
                .get_mut(&self.driver)
                .filter(|e| e.snapshot["operationId"] == self.op)
        {
            if self.stop.is_cancelled() {
                row.snapshot["phase"] = json!("cancelled");
            } else {
                let reason = match row.snapshot["phase"].as_str() {
                    Some("extracting") => "Invalid or unsupported release package",
                    Some("verifying") => "Could not verify or activate this installation",
                    _ => "Could not download and verify the provider release",
                };
                row.snapshot["message"] = json!(reason);
                row.snapshot["phase"] = json!("failed");
            }
            row.stop = None;
        }
        host.setup.signal();
        host.database.config_changes.send_modify(|n| *n += 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_verified_staged_versions_can_replace_the_active_copy() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let base = root(state, "claudeAgent").unwrap();
        fs::create_dir_all(&base).unwrap();
        let external = state.join("other-claude");
        fs::write(&external, b"user-owned").unwrap();
        let stage = base.join("staging");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join(executable("claudeAgent")), b"managed").unwrap();
        let op = id();
        assert!(publish(&base, &stage, "../../oops", &op).is_err());
        publish(&base, &stage, "1.2.3", &op).unwrap();
        assert!(publish(&base, &stage, "1.2.4", &id()).is_err());
        let (v, exe) = current(state, "claudeAgent").unwrap();
        assert_eq!(v, "1.2.3");
        assert_eq!(fs::read(&exe).unwrap(), b"managed");
        assert_eq!(
            providers::runtime(state, &json!({}), "claudeAgent")["binaryPath"],
            json!(exe)
        );
        let settings = json!({"providers":{"claudeAgent":{"binaryPath":external}}});
        assert_eq!(
            providers::runtime(state, &settings, "claudeAgent")["binaryPath"],
            json!(external)
        );
        remove(state, "claudeAgent").unwrap();
        assert!(remove(state, "claudeAgent").is_err());
        assert!(current(state, "claudeAgent").is_none());
        assert!(!exe.exists());
        assert_eq!(fs::read(external).unwrap(), b"user-owned");
    }
    #[test]
    fn crafted_release_metadata_cannot_remove_other_directories() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let base = root(state, "codex").unwrap();
        fs::create_dir_all(&base).unwrap();
        let user = state.join("other");
        fs::create_dir(&user).unwrap();
        fs::write(
            base.join("active.json"),
            json!({"directory":"../../other","version":"1.2.3"}).to_string(),
        )
        .unwrap();
        assert!(remove(state, "codex").is_err());
        assert!(user.exists());
        assert!(root(state, "../../other").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn local_codex_package_requires_all_files_and_the_matching_reported_version() {
        let temp = tempfile::tempdir().unwrap();
        let run = temp.path().join("runtime");
        let file = temp.path().join("archive");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            Default::default(),
        ));
        let metadata =
            json!({"layoutVersion":1,"target":"test","version":"1.2.3","entrypoint":"bin/codex"})
                .to_string();
        for (path, contents) in [
            ("codex-package.json", metadata.as_str()),
            ("bin/codex", "#!/bin/sh\necho codex-cli 1.2.3\n"),
            ("bin/codex-code-mode-host", "demo"),
            ("codex-path/rg", "demo"),
        ] {
            let mut h = tar::Header::new_gnu();
            h.set_size(contents.len() as u64);
            h.set_mode(0o755);
            builder
                .append_data(&mut h, path, contents.as_bytes())
                .unwrap();
        }
        fs::write(&file, builder.into_inner().unwrap().finish().unwrap()).unwrap();
        let stop = CancellationToken::new();
        unpack(&file, &run, "codex", "1.2.3", "test", &stop).unwrap();
        let exe = run.join(executable("codex"));
        assert!(verify(&exe, "1.2.4", &stop).is_err());
        verify(&exe, "1.2.3", &stop).unwrap();
        assert!(
            unpack(
                &file,
                &temp.path().join("bad"),
                "codex",
                "1.2.3",
                "other",
                &stop
            )
            .is_err()
        );
    }
}
