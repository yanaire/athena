//! An opt-in distribution for native builds. Only a local operator chooses
//! the feed and Ed25519 key. RPC callers choose a version and a track.
//! No installer scripts, privileged writes or changes to .app bundles.
use super::*;
use crate::{LocalServer, Shared, Workspace, rpc::Stream};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::digest;
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use url::Url;

const MAX_SIZE: u64 = 1024 * 1024 * 1024;
const MANIFEST_LIMIT: usize = 32 * 1024;

fn checksum(mut file: fs::File) -> Result<String> {
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[derive(Default)]
pub(crate) struct Manager {
    lock: tokio::sync::Mutex<()>,
    restart: tokio_util::sync::CancellationToken,
}
struct Source {
    base: String,
    key: Vec<u8>,
    program: String,
}
impl Source {
    fn from_env() -> Option<Self> {
        crate::policy::check_update(None, None).ok()?;
        let base = crate::policy::feed()
            .map(str::to_owned)
            .or_else(|| env::var("T3_RUST_UPDATE_FEED").ok())?;
        let key = STANDARD.decode(env::var("T3_RUST_UPDATE_KEY").ok()?).ok()?;
        let exe = env::current_exe().ok()?;
        let program = exe.file_stem()?.to_str()?.to_string();
        if key.len() != 32 || !matches!(program.as_str(), "t3" | "t3-server" | "t3-code") {
            return None;
        }
        Some(Self { base, key, program })
    }
    fn name(&self) -> String {
        format!("{}-{}-{}", self.program, env::consts::OS, env::consts::ARCH)
    }
    fn directory(&self, state: &Path) -> PathBuf {
        state.join("managed").join("updates").join(&self.program)
    }
    fn manifest(&self, data: &Value) -> Result<Value> {
        let sig = STANDARD.decode(required(data, "signature")?)?;
        let raw = STANDARD.decode(required(data, "manifest")?)?;
        UnparsedPublicKey::new(&ED25519, &self.key)
            .verify(&raw, &sig)
            .map_err(|_| anyhow::anyhow!("The release signature is invalid"))?;
        let meta: Value = serde_json::from_slice(&raw)?;
        ensure!(
            meta["target"] == self.name() && meta["schema"] == 1,
            "This package does not match the current platform"
        );
        crate::policy::check_update(meta["channel"].as_str(), meta["version"].as_str())?;
        let version = super::update::version(required(&meta, "version")?)?;
        ensure!(
            version >= Version::parse(env!("CARGO_PKG_VERSION"))?,
            "A native release cannot downgrade this installation"
        );
        ensure!(
            matches!(meta["channel"].as_str(), Some("nightly" | "latest")),
            "Unknown release channel"
        );
        let sha = required(&meta, "sha256")?;
        ensure!(
            sha.len() == 64
                && sha
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "Invalid package digest"
        );
        ensure!(
            meta["size"]
                .as_u64()
                .is_some_and(|size| (1..=MAX_SIZE).contains(&size)),
            "Invalid package length"
        );
        Ok(meta)
    }
    fn root(&self, state: &Path) -> Result<PathBuf> {
        let dir = self.directory(state);
        ensure!(
            dir.ancestors().take(3).all(|p| !p.is_symlink()),
            "Update path may not be a link"
        );
        fs::create_dir_all(&dir)?;
        ensure!(
            dir.canonicalize()?.starts_with(state.canonicalize()?),
            "Invalid update directory"
        );
        Ok(dir)
    }
    fn check(&self, dir: &Path, meta: &Value) -> Result<PathBuf> {
        let folder = dir.join(required(meta, "sha256")?);
        let file = folder.join(format!("{}{}", self.program, env::consts::EXE_SUFFIX));
        ensure!(
            !folder.is_symlink() && file.symlink_metadata()?.is_file(),
            "Package must be an ordinary file"
        );
        let source = fs::File::open(&file)?;
        ensure!(
            source.metadata()?.len() == meta["size"].as_u64().unwrap_or_default(),
            "Unexpected executable size"
        );
        ensure!(
            checksum(source)? == meta["sha256"],
            "Executable checksum mismatch"
        );
        Ok(file)
    }
    async fn download(&self, path: &str, mut out: fs::File, limit: u64) -> Result<()> {
        if Path::new(&self.base).is_absolute() {
            let input = Path::new(&self.base).join(path);
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut source = fs::File::open(&input)
                    .context("Release not available in the configured directory")?
                    .take(limit + 1);
                ensure!(
                    std::io::copy(&mut source, &mut out)? <= limit,
                    "Package is too large"
                );
                out.sync_all()?;
                Ok(())
            })
            .await??;
        } else {
            use tokio::io::AsyncWriteExt;
            let mut url = Url::parse(&self.base).context("Invalid release feed")?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "The release feed must use HTTPS or an absolute local path"
            );
            url.path_segments_mut()
                .map_err(|_| anyhow::anyhow!("Invalid release feed"))?
                .pop_if_empty()
                .extend(path.split('/'));
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(180))
                .redirect(reqwest::redirect::Policy::none())
                .build()?;
            let mut response = client
                .get(url)
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("Release download failed"))?;
            ensure!(
                response.status().is_success(),
                "Release unavailable (HTTP {})",
                response.status()
            );
            let mut writer = tokio::fs::File::from_std(out);
            let mut read = 0;
            while let Some(bytes) = response
                .chunk()
                .await
                .map_err(|_| anyhow::anyhow!("Incomplete release download"))?
            {
                read += bytes.len() as u64;
                ensure!(read <= limit, "Release exceeded the expected size");
                writer.write_all(&bytes).await?;
            }
            writer.flush().await?;
            writer.sync_all().await?;
        }
        Ok(())
    }
    async fn stage(&self, state: &Path, input: &Value) -> Result<Value> {
        let version = required(input, "targetVersion")?;
        super::update::version(version)?;
        let track = input["channel"].as_str().unwrap_or("latest");
        ensure!(
            matches!(track, "latest" | "nightly"),
            "Unsupported release track"
        );
        let path = format!("{track}/{version}/{}", self.name());
        let dir = self.root(state)?;
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        self.download(
            &format!("{path}.json"),
            tmp.reopen()?,
            MANIFEST_LIMIT as u64,
        )
        .await?;
        let data: Value =
            serde_json::from_slice(&fs::read(tmp.path())?).context("Invalid release document")?;
        let meta = self.manifest(&data)?;
        ensure!(
            meta["version"] == version && meta["channel"] == track,
            "The release does not match the requested version or track"
        );
        if let Some(n) = input.get("targetDatabaseMigration") {
            ensure!(
                &meta["databaseMigration"] == n,
                "Unconfirmed target database migration"
            );
        }
        if self.check(&dir, &meta).is_err() {
            let target = dir.join(required(&meta, "sha256")?);
            ensure!(!target.is_symlink(), "Unexpected link in release directory");
            fs::create_dir_all(&target)?;
            let file = tempfile::NamedTempFile::new_in(&target)?;
            let size = meta["size"].as_u64().context("Missing size")?;
            self.download(&path, file.reopen()?, size).await?;
            let reader = file.reopen()?;
            ensure!(
                reader.metadata()?.len() == size
                    && tokio::task::spawn_blocking(move || checksum(reader)).await??
                        == meta["sha256"],
                "Incomplete or invalid package"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.as_file()
                    .set_permissions(fs::Permissions::from_mode(0o700))?;
            }
            file.persist(target.join(format!("{}{}", self.program, env::consts::EXE_SUFFIX)))?;
        }
        Ok(data)
    }
}

fn selected(source: &Source, state: &Path) -> Result<Option<PathBuf>> {
    let dir = source.directory(state);
    let active = dir.join("active.json");
    if !active.try_exists()? {
        return Ok(None);
    }
    ensure!(
        !active.is_symlink() && active.metadata()?.len() <= MANIFEST_LIMIT as u64,
        "Invalid update marker"
    );
    source.root(state)?;
    let release = source.manifest(&serde_json::from_slice(&fs::read(active)?)?)?;
    Ok(Some(source.check(&dir, &release)?))
}

/// Called before acquiring the data directory or after the old host has
/// dropped its worker and profile locks. A new app launch verifies again.
pub fn launch_selected_release(state: &Path) -> Result<()> {
    let Some(source) = Source::from_env() else {
        return Ok(());
    };
    let Some(exe) = selected(&source, state)? else {
        return Ok(());
    };
    if exe.canonicalize()? == env::current_exe()?.canonicalize()? {
        return Ok(());
    }
    let mut cmd = Command::new(exe);
    cmd.args(env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec().into())
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

pub(crate) fn available() -> bool {
    Source::from_env().is_some()
}

pub(crate) fn idle(host: &Host) -> Result<()> {
    ensure!(
        !host.terminals.uses(Path::new(""))?,
        "Close active terminals before restarting"
    );
    host.database.read(|db| {
        ensure!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE started>=0)",
                [],
                |r| r.get::<_, bool>(0)
            )?,
            "Wait for active turns to finish before restarting"
        );
        Ok(())
    })
}
fn commit(host: &Host, source: &Source, staged: &Value) -> Result<()> {
    let dir = source.root(&host.state)?;
    let data = &staged["signed"];
    let meta = source.manifest(data)?;
    let file = source.check(&dir, &meta)?;
    ensure!(
        env::current_exe()?.canonicalize()? != file.canonicalize()?,
        "This build is already running"
    );
    idle(host)?;
    let mut marker = tempfile::NamedTempFile::new_in(&dir)?;
    marker.write_all(&serde_json::to_vec(data)?)?;
    marker.as_file().sync_all()?;
    marker.persist(dir.join("active.json"))?;
    host.diagnostics.distribution.restart.cancel();
    Ok(())
}

async fn send(stream: Option<&Stream>, name: &str) -> Result<()> {
    if let Some(out) = stream {
        out.one(json!({"type":"progress","stage":name})).await?;
    }
    Ok(())
}

pub(crate) async fn request(
    host: &Shared,
    name: &str,
    input: &Value,
    owner: &str,
    events: Option<&Stream>,
) -> Result<Value> {
    crate::policy::check_update(input["channel"].as_str(), input["targetVersion"].as_str())?;
    let _guard = host
        .diagnostics
        .distribution
        .lock
        .try_lock()
        .context("Another update is already running")?;
    let source=Source::from_env().context("No signed native release feed configured. Set T3_RUST_UPDATE_FEED and T3_RUST_UPDATE_KEY on the host.")?;
    let desktop = host.origin.is_empty();
    let method = if desktop { "desktop-app" } else { "respawn" };
    let stream = events.filter(|_| name == "server.updateServerWithProgress");
    let stage_only = crate::flag(input, "stageOnly");
    let staged = if name == "server.commitDesktopUpdate" {
        let id = required(input, "requestId")?;
        let data = host
            .database
            .record("distribution", &source.program)?
            .context("No prepared update")?;
        ensure!(
            id == data["id"] && data["owner"] == owner,
            "Update request does not belong to this client"
        );
        data
    } else {
        send(stream, "downloading").await?;
        let signed = source.stage(&host.state, input).await?;
        let row = json!({"id":crate::id(),"owner":owner,"version":input["targetVersion"],"signed":signed});
        host.database.put("distribution", &source.program, &row)?;
        row
    };
    let mut result =
        json!({"targetVersion":staged["version"],"method":method,"updateId":staged["id"]});
    if stage_only {
        result["desktopUpdateToken"] = staged["id"].clone();
    } else {
        send(stream, "installing").await?;
        let (worker, record) = (host.clone(), staged.clone());
        tokio::task::spawn_blocking(move || commit(&worker, &source, &record)).await??;
    }
    if let Some(events) = stream {
        events
            .one(json!({"type":"complete","result":result}))
            .await?;
        return Ok(Value::Null);
    }
    Ok(result)
}

impl Workspace {
    pub fn restart_ready(&self) -> bool {
        self.0.diagnostics.distribution.restart.is_cancelled() && idle(&self.0).is_ok()
    }
}
impl LocalServer {
    pub async fn wait_for_restart(&self) -> Result<bool> {
        let requested = async {
            self.workspace()
                .0
                .diagnostics
                .distribution
                .restart
                .cancelled()
                .await;
            // Allow a client to consume its completion and close normally.
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.tick().await;
            loop {
                interval.tick().await;
                if self.workspace().restart_ready() {
                    break;
                }
            }
        };
        let terminated = async {
            #[cfg(unix)]
            {
                let mut signal =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                signal.recv().await;
                Ok::<(), std::io::Error>(())
            }
            #[cfg(not(unix))]
            std::future::pending::<std::io::Result<()>>().await
        };
        tokio::select! {
            r=tokio::signal::ctrl_c()=>{r?;Ok(false)}
            r=terminated=>{r?;Ok(false)}
            _=requested=>Ok(true),
        }
    }
}
