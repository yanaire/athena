//! A row is made durable before requesting a device. If opening is
//! interrupted, the sweeper reclaims by session id or the unique Expo name.
//! Tokens and remote debugger URLs never enter these records or RPC results.
use super::*;
use chrono::Utc;
use expo::{Expo, Preview};
use simlock::Gateway;
use std::{
    fs,
    io::Write,
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, AtomicI64, Ordering},
};

#[derive(Default)]
pub(crate) struct Leases(Mutex<HashMap<String, Arc<Lease>>>);
enum Remote {
    Expo(Expo, Preview),
    Simlock(Gateway),
}
struct Lease {
    device: Value,
    remote: Remote,
    directory: tempfile::TempDir,
    session: String,
    cwd: PathBuf,
    shutdown: CancellationToken,
    stopping: AtomicBool,
    next_check: AtomicI64,
}
impl Leases {
    pub(super) fn running(&self, key: &str) -> Vec<Value> {
        lock(&self.0)
            .values()
            .filter(|r| host_id(&r.device) == key)
            .map(|r| r.device.clone())
            .collect()
    }
    fn get(&self, host: &str, device: &str) -> Result<Arc<Lease>> {
        lock(&self.0)
            .values()
            .find(|v| {
                host_id(&v.device) == host
                    && s(&v.device, "id") == device
                    && !v.stopping.load(Ordering::SeqCst)
            })
            .cloned()
            .context("Device not found")
    }
}
impl Lease {
    async fn end(&self) -> Result<()> {
        self.stopping.store(true, Ordering::SeqCst);
        let key = s(&self.device, "id");
        match &self.remote {
            Remote::Expo(api, _) => api.stop(key).await,
            Remote::Simlock(api) => api.stop(key).await,
        }
    }
    async fn live(&self) -> Result<bool> {
        let key = s(&self.device, "id");
        let now = Utc::now().timestamp();
        if now < self.next_check.load(Ordering::SeqCst) {
            return Ok(true);
        }
        self.next_check.store(now + 20, Ordering::SeqCst);
        let (alive, interval) = match &self.remote {
            Remote::Expo(api, _) => {
                let data = api.status(key).await?;
                (!matches!(s(&data, "status"), "STOPPED" | "ERRORED"), 45)
            }
            Remote::Simlock(api) => (api.renew(key).await?, 120),
        };
        self.next_check.store(now + interval, Ordering::SeqCst);
        Ok(alive)
    }
}

pub(super) fn write_config(dir: &Path, url: &str, token: &str) -> Result<()> {
    check_token(token)?;
    let mut file = fs::File::create_new(dir.join("agent-device.json"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&serde_json::to_vec(
        &json!({"daemonBaseUrl":url,"daemonAuthToken":token,"stateDir":dir}),
    )?)?;
    Ok(())
}
fn cli(
    dir: &Path,
    cwd: &Path,
    session: &str,
    args: &[String],
    program: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .args(args)
        .arg("--session")
        .arg(session)
        .arg("--config")
        .arg(dir.join("agent-device.json"))
        .arg("--json");
    for key in [
        "DAEMON_BASE_URL",
        "DAEMON_AUTH_TOKEN",
        "CONFIG",
        "STATE_DIR",
        "SESSION",
    ] {
        cmd.env_remove(format!("AGENT_DEVICE_{key}"));
    }
    let limit = if args.first().is_some_and(|v| v == "open") {
        150
    } else {
        30
    };
    process::controlled(
        &mut cmd,
        &[],
        &[0],
        limit,
        4 * 1024 * 1024,
        "agent-device",
        Some(cancel),
    )?;
    Ok(())
}
fn read_id(path: &Path, session: &str) -> Result<String> {
    let file = path
        .join("remote-connections")
        .join(format!("{session}.json"));
    let data: Value =
        serde_json::from_slice(&fs::read(file).context("agent-device did not acquire a lease")?)?;
    Ok(required(&data, "leaseId")?.to_owned())
}
fn program(host: &Host) -> Result<String> {
    tools::agent(&machine::Machine::new(host, &local())?)
        .context("Install agent-device in device settings")
}
async fn acquire(
    host: &Shared,
    row: &mut Value,
    api: &Gateway,
    dir: &Path,
    device: &Value,
    cwd: &Path,
) -> Result<()> {
    let exe = program(host)?;
    let base = api.base();
    write_config(dir, &base, &api.token)?;
    let mut args = vec![
        "open".into(),
        "--platform".into(),
        s(device, "platform").into(),
        "--device".into(),
        s(device, "name").to_owned(),
    ];
    if device["physical"] == true {
        let os = s(device, "version")
            .split_once(' ')
            .context("Missing physical device OS version")?
            .1;
        args.extend(["--physical".to_string(), "--os".to_string(), os.to_string()]);
    }
    let cancel = host.shutdown.clone();
    let name = required(row, "name")?.to_string();
    let (dir, cwd) = (dir.to_owned(), cwd.to_owned());
    let id = tokio::task::spawn_blocking(move || {
        cli(
            &dir,
            &cwd,
            &name,
            &[
                "connect".into(),
                "proxy".into(),
                "--daemon-base-url".into(),
                base,
            ],
            &exe,
            &cancel,
        )?;
        cli(&dir, &cwd, &name, &args, &exe, &cancel)?;
        read_id(&dir, &name)
    })
    .await??;
    row["deviceId"] = json!(id);
    Ok(())
}
fn private_root(host: &Host) -> Result<PathBuf> {
    let root = host.state.join("device").join("leases");
    ensure!(
        !host.state.join("device").is_symlink() && !root.is_symlink(),
        "Unsafe device directory"
    );
    fs::create_dir_all(&root)?;
    Ok(root)
}
fn stored_folder(host: &Host, row: &Value) -> Result<PathBuf> {
    let name = required(row, "folder")?;
    ensure!(
        name.starts_with("lease-") && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "Unsafe lease directory"
    );
    Ok(private_root(host)?.join(name))
}
fn valid_id(raw: &str) -> Result<()> {
    ensure!(
        machine::identifier(raw)
            && raw
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && raw != "."
            && raw != "..",
        "Invalid remote device identifier"
    );
    Ok(())
}
pub(in crate::device) async fn start(
    host: &Shared,
    cfg: &Value,
    device: &Value,
    thread: &str,
) -> Result<Value> {
    validate(cfg)?;
    let eas = cfg["kind"] == "eas";
    let key = required(cfg, "id")?;
    let limit = cfg[if eas {
        "maxConcurrentSessions"
    } else {
        "maxLeases"
    }]
    .as_u64()
    .unwrap_or(2);
    let minutes = if eas {
        cfg["maxSessionMinutes"].as_i64().unwrap_or(30)
    } else {
        cfg["maxLeaseMinutes"].as_i64().unwrap_or(60)
    };
    let cwd = host
        .database
        .read(|db| host.thread_cwd(db, &Projection::load(db, thread)?))?;
    let directory = tempfile::Builder::new()
        .prefix("lease-")
        .tempdir_in(private_root(host)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
    }
    let session = format!("t3-{}", id());
    let started = Utc::now().timestamp();
    let mut row = json!({"name":session,"folder":directory.path().file_name().and_then(|v|v.to_str()),"hostId":key,"kind":cfg["kind"],
        "gatewayUrl":cfg["gatewayUrl"],"started":started,"until":started+60*minutes,"threadId":thread});
    if eas {
        row["appId"] = json!(expo::app_id(&cwd, cfg)?);
    }
    host.database.edit_records(|db| {
        ensure!(
            configured(&crate::db::Database::settings_from(db)?, key)? == *cfg,
            "Device configuration changed"
        );
        ensure!(
            records::list(db, GROUP)?
                .iter()
                .filter(|v| v["hostId"] == key)
                .count()
                < limit as usize,
            "Cloud device limit reached"
        );
        records::put(db, GROUP, &session, &row)
    })?;
    let boot = async {
        if eas {
            let api = Expo::new(host, cfg).await?;
            let id = api.create(cfg, &row, s(device, "platform")).await?;
            valid_id(&id)?;
            row["deviceId"] = json!(id);
            host.database.put(GROUP, &session, &row)?;
            let preview = api
                .connect(&id, s(device, "platform"), directory.path())
                .await?;
            Ok::<_, anyhow::Error>(Remote::Expo(api, preview))
        } else {
            let api = Gateway::new(host, cfg).await?;
            acquire(host, &mut row, &api, directory.path(), device, &cwd).await?;
            valid_id(required(&row, "deviceId")?)?;
            host.database.put(GROUP, &session, &row)?;
            Ok(Remote::Simlock(api))
        }
    };
    let result = tokio::select! {
        _=host.shutdown.cancelled()=>Err(anyhow!("Device open cancelled")),
        r=tokio::time::timeout(Duration::from_secs(220),boot)=>r.unwrap_or_else(|_|Err(anyhow!("Device boot timed out"))),
    };
    let remote = match result {
        Ok(remote) => remote,
        Err(error) => {
            let _ = reap(host, cfg, &row, false).await;
            return Err(error);
        }
    };
    let mut device = device.clone();
    device["id"] = row["deviceId"].clone();
    device["booted"] = json!(true);
    let lease = Arc::new(Lease {
        device: device.clone(),
        remote,
        directory,
        session: session.clone(),
        cwd,
        shutdown: host.shutdown.clone(),
        stopping: AtomicBool::new(false),
        next_check: AtomicI64::new(Utc::now().timestamp() + 30),
    });
    lock(&host.devices.leases.0).insert(session.clone(), lease);
    if configured(&host.database.settings()?, key).as_ref().ok() != Some(cfg)
        || host.shutdown.is_cancelled()
    {
        stop(host, cfg, &device).await?;
        bail!("Device configuration changed");
    }
    Ok(device)
}
fn forget(host: &Shared, row: &Value) -> Result<()> {
    let name = required(row, "name")?;
    let key = required(row, "hostId")?;
    let id = s(row, "deviceId");
    let lease = lock(&host.devices.leases.0).remove(name);
    if !id.is_empty() {
        host.devices.update(|c| {
            c.sessions
                .retain(|v| host_id(v) != key || v["deviceId"] != id);
            c.devices.retain(|v| host_id(v) != key || v["id"] != id);
            c.details.remove(&(key.into(), id.into()));
        });
    }
    if lease.is_none()
        && let Ok(folder) = stored_folder(host, row)
        && folder.is_dir()
        && !folder.is_symlink()
    {
        fs::remove_dir_all(folder)?;
    }
    host.database.delete(GROUP, name)?;
    Ok(())
}
async fn reap(host: &Shared, cfg: &Value, row: &Value, force: bool) -> Result<()> {
    let name = required(row, "name")?;
    let lease = lock(&host.devices.leases.0).get(name).cloned();
    let now = Utc::now().timestamp();
    let expired = row["until"].as_i64().is_none_or(|until| until <= now);
    if let Some(lease) = lease {
        if force || expired || lease.stopping.load(Ordering::SeqCst) {
            lease.end().await?;
        } else if lease.live().await? {
            return Ok(());
        }
    } else if row["kind"] == "eas" {
        let api = Expo::new(host, cfg).await?;
        let id = match row["deviceId"].as_str() {
            Some(id) => Some(id.to_owned()),
            None => api.active(row).await?,
        };
        if let Some(id) = id {
            valid_id(&id)?;
            api.stop(&id).await?;
        } else if now - row["started"].as_i64().unwrap_or(0) < 180 {
            return Ok(());
        }
    } else {
        ensure!(cfg["gatewayUrl"] == row["gatewayUrl"], "Gateway changed");
        let id = row["deviceId"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| read_id(&stored_folder(host, row).ok()?, name).ok());
        if let Some(id) = id {
            valid_id(&id)?;
            Gateway::new(host, cfg).await?.stop(&id).await?;
        }
    }
    forget(host, row)
}
pub(in crate::device) async fn stop(host: &Shared, cfg: &Value, d: &Value) -> Result<()> {
    let row = host
        .database
        .list(GROUP)?
        .into_iter()
        .find(|v| v["hostId"] == cfg["id"] && v["deviceId"] == d["id"])
        .context("Device not found")?;
    reap(host, cfg, &row, true).await
}
async fn maintain(host: &Shared, settings: &Value, force: bool) -> Result<()> {
    let mut failed = false;
    for row in host.database.list(GROUP)? {
        let key = required(&row, "hostId")?;
        let gate = host.devices.gate(key);
        let guard = if force {
            gate.lock().await
        } else if let Ok(g) = gate.try_lock() {
            g
        } else {
            continue;
        };
        let Some(row) = host.database.record(GROUP, required(&row, "name")?)? else {
            continue;
        };
        let cfg = rows(
            settings,
            if row["kind"] == "eas" {
                "easDeviceHosts"
            } else {
                "simlockDeviceHosts"
            },
        )
        .iter()
        .find(|v| v["id"] == key)
        .unwrap_or(&Value::Null);
        let end = force || configured(settings, key).is_err();
        if reap(host, cfg, &row, end).await.is_err() {
            failed = true;
            host.devices.update(|cache|{cache.statuses.insert(key.into(),json!({"status":"failed","detail":"Could not confirm cloud device status. Retrying."}));});
        }
        drop(guard);
    }
    ensure!(
        !failed,
        "Cloud shutdown not confirmed, cleanup will be retried"
    );
    Ok(())
}
pub(in crate::device) async fn stop_all(host: &Shared, settings: &Value) -> Result<()> {
    maintain(host, settings, true).await
}
pub(crate) async fn service(host: Shared) {
    let mut config = host.database.config_changes.subscribe();
    loop {
        config.borrow_and_update();
        if let Ok(settings) = host.database.settings() {
            if !flag(&settings, "enableDeviceSupport") {
                host.devices.hubs.stop();
            }
            let _ = maintain(&host, &settings, false).await;
        }
        tokio::select! {
            _=host.shutdown.cancelled()=>break,
            _=config.changed()=>{},
            _=tokio::time::sleep(Duration::from_secs(15))=>{}
        }
    }
    host.devices.hubs.stop();
    if let Ok(settings) = host.database.settings() {
        let _ = tokio::time::timeout(Duration::from_secs(18), stop_all(&host, &settings)).await;
    }
}

async fn command(host: &Shared, lease: Arc<Lease>, mut args: Vec<String>) -> Result<()> {
    let exe = program(host)?;
    if let Remote::Expo(_, preview) = &lease.remote {
        let platform = s(&lease.device, "platform");
        args.extend([
            "--platform".into(),
            platform.into(),
            if platform == "ios" {
                "--udid".into()
            } else {
                "--serial".into()
            },
            preview.device.clone(),
        ]);
    }
    tokio::task::spawn_blocking(move || {
        cli(
            lease.directory.path(),
            &lease.cwd,
            &lease.session,
            &args,
            &exe,
            &lease.shutdown,
        )
    })
    .await?
}
pub(in crate::device) async fn send_input(
    host: &Shared,
    device: &Value,
    args: Vec<String>,
) -> Result<()> {
    let lease = host.devices.leases.get(host_id(device), s(device, "id"))?;
    command(host, lease, args).await
}
pub(in crate::device) async fn action(
    host: &Shared,
    _cfg: &Value,
    device: &Value,
    input: &Value,
) -> Result<()> {
    let args = match s(input, "type") {
        "launchApp" => vec!["open".to_owned(), actions::application(input)?.into()],
        "terminateApp" => vec!["close".into(), actions::application(input)?.into()],
        "openUrl" => vec!["open".into(), actions::target_url(input)?.into()],
        "setAppearance" if matches!(s(input, "value"), "light" | "dark") => vec![
            "settings".into(),
            "appearance".into(),
            s(input, "value").into(),
        ],
        _ => bail!("{}:Action unsupported", s(device, "platform")),
    };
    send_input(host, device, args).await
}
pub(in crate::device) async fn screenshot(host: &Shared, device: &Value) -> Result<Vec<u8>> {
    let lease = host.devices.leases.get(host_id(device), s(device, "id"))?;
    match &lease.remote {
        Remote::Expo(_, preview) => {
            let prefix = if device["platform"] == "ios" {
                ""
            } else {
                "/vendor/serve-emu"
            };
            let mut res = client()?
                .get(format!("{}{prefix}/api/screenshot", preview.origin))
                .query(&[("device", &preview.device)])
                .bearer_auth(&preview.token)
                .send()
                .await
                .map_err(|_| anyhow!("Failed to reach the preview service"))?;
            ensure!(res.status().is_success(), "Screenshot unavailable");
            let mut bytes = Vec::new();
            while let Some(chunk) = res.chunk().await? {
                ensure!(
                    bytes.len() + chunk.len() <= 24 * 1024 * 1024,
                    "Screenshot too large"
                );
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        }
        Remote::Simlock(_) => {
            let file = tempfile::Builder::new()
                .suffix(".png")
                .tempfile_in(lease.directory.path())?;
            command(
                host,
                lease,
                vec![
                    "screenshot".into(),
                    file.path().to_string_lossy().into_owned(),
                ],
            )
            .await?;
            ensure!(
                file.path().metadata()?.len() <= 24 * 1024 * 1024,
                "Screenshot too large"
            );
            Ok(fs::read(file.path())?)
        }
    }
}
pub(in crate::device) fn upstream(
    host: &Host,
    key: &str,
    path: &str,
    params: &mut BTreeMap<String, String>,
) -> Result<transport::Target> {
    let helper = path
        .strip_prefix("/vendor/serve-sim/helper/")
        .and_then(|v| v.split_once('/'));
    let id = helper
        .map(|v| v.0)
        .or_else(|| params.get("device").map(String::as_str));
    let lease = if let Some(id) = id {
        host.devices.leases.get(key, id)?
    } else {
        let rows = host.devices.leases.running(key);
        ensure!(rows.len() == 1, "Select a remote device");
        host.devices.leases.get(key, s(&rows[0], "id"))?
    };
    match &lease.remote {
        Remote::Expo(_, preview) => {
            let ios = lease.device["platform"] == "ios";
            let protocol = if ios { "serve-sim" } else { "serve-emu" };
            let route = path
                .strip_prefix(&format!("/vendor/{protocol}/"))
                .context("Unsupported preview route")?;
            let mut url = endpoint(&preview.origin)?;
            if let Some((_, tail)) = helper {
                ensure!(
                    !matches!(preview.device.as_str(), "." | ".."),
                    "Invalid preview device"
                );
                url.path_segments_mut()
                    .map_err(|_| anyhow!("Invalid preview URL"))?
                    .push("helper")
                    .push(&preview.device)
                    .extend(tail.split('/'));
            } else if ios {
                url.set_path(route);
            } else {
                url.set_path(path);
            }
            if params.contains_key("device") {
                params.insert("device".into(), preview.device.clone());
            }
            Ok(transport::Target {
                url,
                token: preview.token.clone(),
                protocol: Some(format!("{protocol}.token.{}", preview.token)),
            })
        }
        Remote::Simlock(api) => {
            let action = if helper.is_some_and(|(_, p)| p == "stream.avcc") {
                "stream"
            } else if path == "/vendor/serve-sim/helper/ws" {
                "input"
            } else {
                bail!("Unsupported Simlock route")
            };
            params.clear();
            Ok(transport::Target {
                url: endpoint(&format!("{}/{action}", api.route(s(&lease.device, "id"))))?,
                token: api.token.clone(),
                protocol: None,
            })
        }
    }
}
pub(in crate::device) fn launch_args(host: &Host, device: &Value) -> Result<(String, Vec<String>)> {
    let lease = host.devices.leases.get(host_id(device), s(device, "id"))?;
    let mut args = vec![
        "--config".into(),
        lease
            .directory
            .path()
            .join("agent-device.json")
            .to_string_lossy()
            .to_string(),
    ];
    if let Remote::Expo(_, preview) = &lease.remote {
        args.extend([
            "--platform".to_string(),
            s(device, "platform").into(),
            if device["platform"] == "ios" {
                "--udid".into()
            } else {
                "--serial".into()
            },
            preview.device.clone(),
        ]);
    }
    Ok((lease.session.clone(), args))
}
