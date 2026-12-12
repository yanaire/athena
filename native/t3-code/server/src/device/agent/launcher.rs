//! An agent gets a revocable executable for one device. The command
//! delegates to the live Rust host through the local control socket. In
//! particular, there are no signed endpoint URLs or tokens in the prompt.
use super::*;
use std::{env, fs, io::Write};

const NAME: &str = if cfg!(windows) {
    "t3-device.exe"
} else {
    "t3-device"
};
struct Handle {
    opened: Value,
    dir: tempfile::TempDir,
}
#[derive(Default)]
pub(crate) struct Launchers(Mutex<HashMap<String, Handle>>);
impl Launchers {
    pub(in crate::device) fn retain(&self, sessions: &[Value]) {
        lock(&self.0).retain(|_, v| sessions.contains(&v.opened));
    }
    pub(super) fn create(&self, host: &Host, opened: &Value) -> Result<String> {
        let mut all = lock(&self.0);
        if let Some(existing) = all.values().find(|v| v.opened == *opened) {
            return Ok(existing
                .dir
                .path()
                .join(NAME)
                .to_string_lossy()
                .into_owned());
        }
        let dir = tempfile::Builder::new().prefix("t3-device-").tempdir()?;
        let key = id();
        let path = dir.path().join(NAME);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
            symlink(env::current_exe()?, &path)?;
        }
        #[cfg(windows)]
        {
            let current = env::current_exe()?;
            if fs::hard_link(&current, &path).is_err() {
                fs::copy(current, &path)?;
            }
        }
        fs::File::create_new(dir.path().join("session.json"))?
            .write_all(&serde_json::to_vec(&json!({"state":host.state,"key":key}))?)?;
        all.insert(
            key,
            Handle {
                opened: opened.clone(),
                dir,
            },
        );
        Ok(path.to_string_lossy().into_owned())
    }
}
pub fn selected() -> bool {
    env::args_os()
        .next()
        .is_some_and(|v| Path::new(&v).file_name().is_some_and(|name| name == NAME))
}
pub async fn run() -> Result<()> {
    let mut args = env::args_os();
    let path = PathBuf::from(args.next().context("Missing device command")?);
    let record = path
        .parent()
        .context("Invalid device command")?
        .join("session.json");
    ensure!(
        !record.is_symlink() && record.metadata()?.len() <= 32 * 1024,
        "Invalid device session"
    );
    let meta: Value = serde_json::from_slice(&fs::read(record)?)?;
    let args = args
        .map(|v| {
            v.into_string()
                .map_err(|_| anyhow!("Invalid device argument"))
        })
        .collect::<Result<Vec<_>>>()?;
    let data = crate::local::request(
        Path::new(required(&meta, "state")?),
        "host.agentDevice",
        json!({"key":meta["key"],"args":args}),
    )
    .await?;
    std::io::stdout().write_all(&STANDARD.decode(s(&data, "bytes"))?)?;
    Ok(())
}
pub(super) fn target_args(
    host: &Host,
    cfg: &Value,
    device: &Value,
    thread: &str,
) -> Result<(String, Vec<String>)> {
    if is_remote(cfg) {
        return cloud::launch_args(host, device);
    }
    let platform = s(device, "platform");
    let session = crate::digest(json!([thread, cfg["id"], device["id"]]).to_string());
    Ok((
        format!("t3-{}", &session[..24]),
        vec![
            "--platform".into(),
            platform.into(),
            if platform == "ios" {
                "--udid".into()
            } else {
                "--serial".into()
            },
            s(device, "id").into(),
        ],
    ))
}
fn arguments(args: &Value) -> Result<Vec<String>> {
    let mut out = vec![];
    let args = args.as_array().context("Missing device arguments")?;
    ensure!(
        !args.is_empty() && args.len() <= 100,
        "Invalid agent-device command"
    );
    for arg in args {
        let value = arg.as_str().context("Invalid device argument")?;
        let flag = value
            .split('=')
            .next()
            .unwrap_or_default()
            .replace('_', "-");
        ensure!(
            !matches!(
                flag.as_str(),
                "--session"
                    | "--config"
                    | "--platform"
                    | "--udid"
                    | "--serial"
                    | "--device"
                    | "--state-dir"
                    | "--host"
                    | "--port"
                    | "--session-id"
            ) && !flag.starts_with("--daemon-")
                && !flag.starts_with("--remote-"),
            "This option is set by T3"
        );
        ensure!(
            value.len() <= 64 * 1024 && !value.contains('\0'),
            "Invalid device argument"
        );
        out.push(value.to_owned());
    }
    ensure!(
        !out[0].starts_with('-')
            && !matches!(
                out[0].as_str(),
                "connect" | "disconnect" | "daemon" | "sessions" | "session" | "config"
            ),
        "Unsupported session operation"
    );
    Ok(out)
}
pub(crate) async fn execute(host: &Shared, input: &Value) -> Result<Value> {
    let opened = lock(&host.devices.launchers.0)
        .get(required(input, "key")?)
        .context("Device session expired")?
        .opened
        .clone();
    let thread = required(&opened, "threadId")?;
    let settings = host.database.settings()?;
    let (cfg, device) = identify(host, &settings, &opened).await?;
    let cwd = host.database.read(|db| {
        let row = Projection::load(db, thread)?;
        let thread = &row.0["thread"];
        ensure!(
            thread["archivedAt"].is_null()
                && thread["interactionMode"] != "plan"
                && available(&settings, thread),
            "Device access revoked"
        );
        host.thread_cwd(db, &row)
    })?;
    ensure!(
        lock(&host.devices.cache).sessions.contains(&opened),
        "Device session expired"
    );
    let (session, mut extra) = target_args(host, &cfg, &device, thread)?;
    let mut args = arguments(&input["args"])?;
    args.append(&mut extra);
    args.extend(["--session".to_owned(), session]);
    let machine_cfg = if is_remote(&cfg) { local() } else { cfg };
    let machine = Machine::new(host, &machine_cfg)?;
    let bytes = tokio::task::spawn_blocking(move || {
        let program = tools::agent(&machine).context("Install agent-device on this device host")?;
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        let mut cmd = machine.command(&program, &args)?;
        cmd.current_dir(cwd);
        for key in [
            "DAEMON_BASE_URL",
            "DAEMON_AUTH_TOKEN",
            "CONFIG",
            "STATE_DIR",
            "SESSION",
        ] {
            cmd.env_remove(format!("AGENT_DEVICE_{key}"));
        }
        process::controlled(
            &mut cmd,
            &[],
            &[0],
            70,
            5 * 1024 * 1024,
            "agent-device",
            Some(&machine.stop),
        )
    })
    .await??;
    ensure!(
        lock(&host.devices.cache).sessions.contains(&opened),
        "Device session expired"
    );
    Ok(json!({"bytes":STANDARD.encode(bytes)}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_device_targets_cannot_be_replaced() {
        for args in [
            json!(["open", "--config=something"]),
            json!(["connect", "proxy"]),
            json!(["apps", "--udid", "s"]),
            json!(["press", "--daemon-base-url=x"]),
        ] {
            assert!(arguments(&args).is_err());
        }
        assert!(arguments(&json!(["snapshot", "-i"])).is_ok());
    }
}
