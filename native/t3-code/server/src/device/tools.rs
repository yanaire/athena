//! Optional third-party device helpers are versioned independently from
//! the application. Discovery never installs or updates a helper.
use super::*;
use machine::{Machine, locate};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

struct Package {
    key: &'static str,
    name: &'static str,
    entry: &'static str,
    version: &'static str,
}
const HUB: Package = Package {
    key: "hub",
    name: "expo-device-hub",
    entry: "dist/server/cli.mjs",
    version: "0.26.1",
};
const AGENT: Package = Package {
    key: "agent",
    name: "agent-device",
    entry: "bin/agent-device.mjs",
    version: "0.21.41",
};
impl Package {
    fn folder(&self, state: &Path) -> PathBuf {
        state.join("device").join(self.key).join(self.version)
    }
    fn root(&self, state: &Path) -> PathBuf {
        self.folder(state).join("node_modules").join(self.name)
    }
    fn entry(&self, state: &Path) -> PathBuf {
        self.root(state).join(self.entry)
    }
    fn installed(&self, state: &Path) -> bool {
        let dir = self.folder(state);
        !dir.is_symlink()
            && fs::read_to_string(dir.join("installed")).is_ok_and(|v| v == self.version)
            && self.entry(state).is_file()
    }
    fn external(&self, m: &Machine) -> Option<String> {
        m.text(self.name, &["--version"])
            .ok()?
            .split_whitespace()
            .find_map(|v| {
                let raw = v.trim_start_matches('v');
                semver::Version::parse(raw).is_ok().then(|| raw.to_string())
            })
    }
}
pub(super) fn inspect(m: &Machine, summary: &mut Value) {
    for (p, key) in [(&HUB, "hubInstalled"), (&AGENT, "agentDeviceInstalled")] {
        let mut installed = Vec::new();
        if !m.remote() && p.installed(&m.state) {
            installed.push(p.version.into());
        }
        if let Some(v) = p.external(m)
            && !installed.contains(&v)
        {
            installed.push(v);
        }
        summary[key] = json!(!installed.is_empty());
        summary["tools"][p.key] = json!({"requiredVersion":p.version,"installedVersions":installed,"runningVersion":null});
    }
}
pub(super) fn helper(m: &Machine, file: &str) -> Option<String> {
    if m.remote() {
        let name = Path::new(file).file_name()?.to_str()?;
        return m
            .text("which", &[name])
            .ok()
            .filter(|path| path.starts_with('/') && !path.contains('\n'));
    }
    let path = HUB.root(&m.state).join("vendor/serve-sim/dist").join(file);
    if path.is_file() {
        return path.to_str().map(str::to_string);
    }
    locate(Path::new(file).file_name()?.to_str()?)?
        .to_str()
        .map(str::to_owned)
}
pub(super) fn agent(m: &Machine) -> Option<String> {
    if m.remote() {
        return m
            .text("which", &[AGENT.name])
            .ok()
            .filter(|v| v.starts_with('/') && !v.contains('\n'));
    }
    if AGENT.installed(&m.state) {
        return AGENT.entry(&m.state).to_str().map(str::to_string);
    }
    locate(AGENT.name)?.to_str().map(str::to_string)
}
pub(super) async fn update(host: &Shared, kind: &str) -> Result<()> {
    let p = match kind {
        "agent" => AGENT,
        "hub" => HUB,
        _ => bail!("Invalid device tool"),
    };
    if p.installed(&host.state) {
        return Ok(());
    }
    let host = host.clone();
    tokio::task::spawn_blocking(move || {
        let npm = locate("npm").context("npm not found")?;
        let dest = p.folder(&host.state);
        let parent = dest.parent().context("Missing device directory")?;
        ensure!(
            !host.state.join("device").is_symlink() && !parent.is_symlink(),
            "Invalid device directory"
        );
        fs::create_dir_all(parent)?;
        let stage = tempfile::tempdir_in(parent)?;
        let path = stage.path();
        let mut command = Command::new(npm);
        command
            .current_dir(path)
            .args([
                "install",
                "--no-audit",
                "--no-fund",
                "--no-save",
                "--no-package-lock",
                "--prefix",
            ])
            .arg(path)
            .arg(format!("{}@{}", p.name, p.version));
        process::controlled(
            &mut command,
            &[],
            &[0],
            240,
            2 * 1024 * 1024,
            "device tool install",
            Some(&host.shutdown),
        )?;
        let package = path.join("node_modules").join(p.name);
        let manifest: Value = serde_json::from_slice(&fs::read(package.join("package.json"))?)?;
        let entry = package.join(p.entry);
        ensure!(
            manifest["name"] == p.name
                && manifest["version"] == p.version
                && entry.is_file()
                && entry.canonicalize()?.starts_with(package.canonicalize()?),
            "Device helper does not match its pinned package"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&entry, fs::Permissions::from_mode(0o700))?;
        }
        fs::write(path.join("installed"), p.version)?;
        if dest.exists() {
            if p.installed(&host.state) {
                return Ok(());
            }
            fs::rename(&dest, parent.join(format!("incomplete-{}", id())))?;
        }
        fs::rename(path, dest)?;
        Ok(())
    })
    .await?
}

#[derive(Default)]
pub(super) struct Hubs {
    local: Mutex<Option<Arc<Server>>>,
    launch: AsyncMutex<()>,
}
pub(super) struct Server {
    pub origin: String,
    pub token: String,
    child: Mutex<Child>,
}
impl Drop for Server {
    fn drop(&mut self) {
        process::end(&mut lock(&self.child));
    }
}
impl Hubs {
    pub fn stop(&self) {
        lock(&self.local).take();
    }
    pub async fn running(&self, host: &Shared) -> Result<Option<Arc<Server>>> {
        let _guard = self.launch.lock().await;
        if let Some(server) = lock(&self.local).clone()
            && lock(&server.child).try_wait()?.is_none()
        {
            return Ok(Some(server));
        }
        if !HUB.installed(&host.state) && locate(HUB.name).is_none() {
            return Ok(None);
        }
        let state = host.state.clone();
        let server = Arc::new(tokio::task::spawn_blocking(move || start(&state)).await??);
        ensure!(
            host.database.settings()?["enableDeviceSupport"] == true,
            "Device support is disabled"
        );
        *lock(&self.local) = Some(server.clone());
        Ok(Some(server))
    }
}
fn token(reader: impl Read + Send + 'static, tx: mpsc::SyncSender<String>) {
    std::thread::spawn(move || {
        let mut sent = false;
        let mut input = BufReader::new(reader);
        loop {
            let mut line = Vec::new();
            if !matches!((&mut input).take(16384).read_until(b'\n',&mut line),Ok(n) if n>0) {
                return;
            }
            if !sent && let Some((_, part)) = String::from_utf8_lossy(&line).split_once("token=") {
                let secret: String = part
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || "._~-".contains(*c))
                    .take(512)
                    .collect();
                if !secret.is_empty() {
                    let _ = tx.try_send(secret);
                    sent = true;
                }
            }
        }
    });
}
fn start(state: &Path) -> Result<Server> {
    let reserved = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = reserved.local_addr()?.port();
    let root = state.join("device").join("hub-data");
    fs::create_dir_all(&root)?;
    ensure!(!root.is_symlink(), "Invalid hub directory");
    let mut cmd = if HUB.installed(state) {
        let mut cmd = Command::new(locate("node").context("Device hub requires Node")?);
        cmd.arg(HUB.entry(state));
        cmd
    } else {
        Command::new(locate(HUB.name).context("Device hub unavailable")?)
    };
    process::isolate(&mut cmd);
    cmd.current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("EXPO_DEVICE_HUB_STATE_DIR", &root)
        .args([
            "--port",
            &port.to_string(),
            "--host",
            "127.0.0.1",
            "--require-token",
            "--hide-sidebar",
            "--hide-boot-device",
        ]);
    drop(reserved);
    let mut child = cmd.spawn()?;
    let (send, receive) = mpsc::sync_channel(1);
    token(child.stdout.take().unwrap(), send.clone());
    token(child.stderr.take().unwrap(), send);
    let mut server = Server {
        origin: format!("http://127.0.0.1:{port}"),
        token: String::new(),
        child: Mutex::new(child),
    };
    server.token = receive
        .recv_timeout(Duration::from_secs(30))
        .context("Device hub could not start")?;
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_is_only_the_hub_query_value() {
        let (tx, rx) = mpsc::sync_channel(1);
        token(
            &b"Server: http://127.0.0.1/?token=sample-test&next=1\n"[..],
            tx,
        );
        assert_eq!(rx.recv().unwrap(), "sample-test");
    }
}
