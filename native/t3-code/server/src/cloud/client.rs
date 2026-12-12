use super::*;
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
};
use tempfile::NamedTempFile;

static RELEASE: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../contracts/relay.json")).unwrap());
const MAX: u64 = 192 * 1024 * 1024;
const NAME: &str = if cfg!(windows) {
    "cloudflared.exe"
} else {
    "cloudflared"
};
const OVERRIDE: &str = "T3CODE_CLOUDFLARED_PATH";
fn pinned() -> &'static str {
    s(&RELEASE, "version")
}
fn platform() -> &'static str {
    match env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        v => v,
    }
}
fn arch() -> &'static str {
    match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        v => v,
    }
}
fn target() -> String {
    format!("{}-{}", platform(), arch())
}
fn asset() -> &'static Value {
    &RELEASE["targets"][target()]
}
fn managed(root: &Path, version: &str) -> PathBuf {
    root.join(version).join(target()).join(NAME)
}
fn custom() -> Option<PathBuf> {
    env::var(OVERRIDE)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
fn version(output: &str) -> Option<Version> {
    static PATTERN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\b(\d{4})\.(\d{1,2})\.(\d+)\b").unwrap());
    let m = PATTERN.captures(output)?;
    Some(Version::new(
        m[1].parse().ok()?,
        m[2].parse().ok()?,
        m[3].parse().ok()?,
    ))
}
fn candidate(path: &Path, source: &str, expected: Option<&str>) -> Option<Value> {
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let output = process::output(
        std::process::Command::new(path).arg("--version"),
        &[],
        &[0],
        10,
        64 * 1024,
        "relay version",
    )
    .ok()?;
    let value = version(&String::from_utf8_lossy(&output))?;
    if value < Version::parse(s(&RELEASE, "minimum")).ok()?
        || expected.is_some_and(|v| v != value.to_string())
    {
        return None;
    }
    Some(
        json!({"status":"available","executablePath":path,"source":source,"version":value.to_string()}),
    )
}
fn find(root: &Path, installing: bool) -> Option<Value> {
    if let Some(path) = custom() {
        return candidate(&path, "override", None);
    }
    if let Some(info) = candidate(&managed(root, pinned()), "managed", Some(pinned())) {
        return Some(info);
    }
    if installing {
        return None;
    }
    let mut list = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|v| version(&v).filter(|n| n.to_string() == v && v != pinned()))
        .collect::<Vec<_>>();
    list.sort_unstable_by(|a, b| b.cmp(a));
    for v in list.into_iter().take(12) {
        let value = v.to_string();
        if let Some(info) = candidate(&managed(root, &value), "managed", Some(&value)) {
            return Some(info);
        }
    }
    for dir in
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|p| p.is_absolute())
    {
        if let Some(info) = candidate(&dir.join(NAME), "path", None) {
            return Some(info);
        }
    }
    None
}
pub(super) async fn resolve(host: &Host, installing: bool) -> Result<Value> {
    let root = host.state.join("tools/cloudflared");
    let found = tokio::task::spawn_blocking(move || find(&root, installing)).await?;
    Ok(found.unwrap_or_else(|| {
        if asset().is_null() && custom().is_none() {
            json!({"status":"unsupported","platform":platform(),"arch":arch(),"version":pinned()})
        } else {
            json!({"status":"missing","version":pinned()})
        }
    }))
}

#[derive(Debug)]
struct Failed(&'static str, &'static str);
impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Failed {}
pub(crate) fn relay_failure(error: &anyhow::Error) -> Value {
    if !crate::policy::allowed("connect") {
        return json!({"_tag":"RelayClientInstallFailedError","reason":"managed_by_policy",
            "message":error.to_string()});
    }
    let problem = error.downcast_ref::<Failed>();
    json!({"_tag":"RelayClientInstallFailedError","reason":problem.map_or("write_failed",|e|e.0),
        "message":problem.map_or("Could not install the relay client in this profile",|e|e.1)})
}
async fn report(host: &Host, stream: Option<&Stream>, stage: &str) -> Result<()> {
    let progress = json!({"type":"progress","stage":stage});
    host.connect.progress.send_replace(progress.clone());
    if let Some(stream) = stream {
        stream.one(progress).await?;
    }
    Ok(())
}
fn folders(state: &Path) -> Result<PathBuf> {
    let mut path = state.to_path_buf();
    for part in ["tools", "cloudflared", pinned(), &target()] {
        path.push(part);
        ensure!(!path.is_symlink(), "Invalid relay directory");
        fs::create_dir_all(&path)?;
    }
    Ok(path)
}
async fn exclusive(dir: &Path) -> Result<fs::File> {
    let lock = dir.join("install.lock");
    ensure!(!lock.is_symlink(), "Invalid relay lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    for _ in 0..100 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Err(Failed(
        "install_locked",
        "Another relay client installation is running",
    )
    .into())
}
async fn download(url: &str, dir: &Path) -> Result<(NamedTempFile, String)> {
    use tokio::io::AsyncWriteExt;
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()?;
    let mut data = client.get(url).send().await?.error_for_status()?;
    let mut count = 0;
    let mut hash = Sha256::new();
    let file = NamedTempFile::new_in(dir)?;
    let mut to = tokio::fs::File::from_std(file.reopen()?);
    while let Some(chunk) = data.chunk().await? {
        count += chunk.len() as u64;
        ensure!(count <= MAX, "Oversized relay archive");
        hash.update(&chunk);
        to.write_all(&chunk).await?;
    }
    to.flush().await?;
    to.sync_all().await?;
    Ok((file, format!("{:x}", hash.finalize())))
}
fn unpack(download: NamedTempFile, tgz: bool, dir: &Path) -> Result<NamedTempFile> {
    let mut executable = if tgz {
        let raw = download.reopen()?;
        let mut archive =
            tar::Archive::new(flate2::read::GzDecoder::new(raw).take(MAX + 512 * 1024));
        let mut result = None;
        for item in archive.entries()? {
            let mut item = item?;
            let name = item.path()?;
            if name.file_name() != Some(std::ffi::OsStr::new(NAME)) {
                continue;
            }
            ensure!(
                item.header().entry_type().is_file() && item.size() <= MAX && result.is_none(),
                "Invalid relay archive"
            );
            let mut file = NamedTempFile::new_in(dir)?;
            io::copy(&mut item, &mut file)?;
            result = Some(file);
        }
        result.context("The relay executable is missing")?
    } else {
        download
    };
    executable.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        executable
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    executable.as_file().sync_all()?;
    Ok(executable)
}

async fn activate(
    archive: NamedTempFile,
    hash: &str,
    release: &Value,
    dir: &Path,
    host: &Host,
    stream: Option<&Stream>,
) -> Result<Value> {
    report(host, stream, "verifying").await?;
    if release["sha256"] != hash {
        return Err(Failed(
            "invalid_checksum",
            "The relay client checksum did not match the pinned release",
        )
        .into());
    }
    report(host, stream, "installing").await?;
    let path = dir.to_owned();
    let tgz = release["archive"] == "tgz";
    let file = tokio::task::spawn_blocking(move || unpack(archive, tgz, &path)).await??;
    report(host, stream, "validating").await?;
    // Close the writable handle before executing the candidate on Linux.
    let file = file.into_temp_path();
    let path = file.to_path_buf();
    let ok =
        tokio::task::spawn_blocking(move || candidate(&path, "managed", Some(pinned())).is_some())
            .await?;
    if !ok {
        return Err(Failed(
            "validation_failed",
            "Relay client version validation failed",
        )
        .into());
    }
    report(host, stream, "activating").await?;
    let destination = dir.join(NAME);
    ensure!(
        !destination.is_symlink(),
        "Invalid relay client destination"
    );
    file.persist(&destination)?;
    Ok(
        json!({"status":"available","source":"managed","version":pinned(),"executablePath":destination}),
    )
}
async fn install(host: &Host, stream: Option<&Stream>) -> Result<Value> {
    report(host, stream, "checking").await?;
    let status = resolve(host, true).await?;
    if status["status"] == "available" {
        return Ok(status);
    }
    if custom().is_some() {
        return Err(Failed(
            "override_missing",
            "T3CODE_CLOUDFLARED_PATH does not name a compatible relay client",
        )
        .into());
    }
    if asset().is_null() {
        return Err(Failed("unsupported_platform", "No relay client for this platform").into());
    }
    let dir = folders(&host.state)?;
    report(host, stream, "waiting_for_lock").await?;
    let _lock = exclusive(&dir).await?;
    let status = resolve(host, true).await?;
    if status["status"] == "available" {
        return Ok(status);
    }
    report(host, stream, "downloading").await?;
    let (file, hash) = download(required(asset(), "url")?, &dir)
        .await
        .map_err(|_| Failed("download_failed", "Relay client download failed"))?;
    activate(file, &hash, asset(), &dir, host, stream).await
}
pub(crate) async fn relay_request(
    host: &Shared,
    method: &str,
    stream: Option<&Stream>,
) -> Result<Value> {
    if method == "cloud.getRelayClientStatus" {
        return resolve(host, false).await;
    }
    ensure!(
        method == "cloud.installRelayClient",
        "Unknown relay command"
    );
    crate::policy::require("connect")?;
    let value = tokio::select! {
        result=install(host,stream)=>result,
        _=host.shutdown.cancelled()=>bail!("Server stopped")
    };
    match value {
        Ok(status) => {
            let data = json!({"type":"complete","status":status});
            host.connect.progress.send_replace(data.clone());
            if let Some(stream) = stream {
                stream.one(data).await?;
                return Ok(Value::Null);
            }
            Ok(status)
        }
        Err(error) => {
            host.connect.progress.send_replace(relay_failure(&error));
            Err(error)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_and_versions() {
        assert!(
            version("cloudflared version 2026.10.4 (local)").unwrap()
                >= Version::parse(s(&RELEASE, "minimum")).unwrap()
        );
        assert_eq!(version("v1.7.0"), None);
        assert_eq!(RELEASE["targets"].as_object().unwrap().len(), 6);
    }
    #[test]
    fn only_a_regular_executable_is_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = NamedTempFile::new_in(dir.path()).unwrap();
        {
            let gz = flate2::write::GzEncoder::new(&mut file, flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            for name in ["unused", NAME] {
                let mut header = tar::Header::new_gnu();
                header.set_size(4);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, name, &b"test"[..]).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap();
        }
        let result = unpack(file, true, dir.path()).unwrap();
        assert_eq!(fs::read(result.path()).unwrap(), b"test");
        assert!(!dir.path().join("unused").exists());
    }
}
