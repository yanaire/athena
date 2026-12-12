//! Unpack runtime releases into fresh private directories. Archive owners,
//! permissions, links and special files are never restored.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;
const MAX_CONTENTS: u64 = 4 * MAX_DOWNLOAD;

pub(crate) fn relative(name: &str) -> Result<&str> {
    let path = name.strip_suffix('/').unwrap_or(name);
    ensure!(
        path.len() <= 4096
            && !path.contains(['\\', ':'])
            && !path.contains(char::is_control)
            && path
                .split('/')
                .all(|p| !matches!(p, "" | "." | "..") && !p.ends_with([' ', '.'])),
        "Invalid package path"
    );
    Ok(path)
}

fn destination(root: &Path, name: &str, size: u64, allowed: &mut u64) -> Result<PathBuf> {
    *allowed = allowed
        .checked_sub(size)
        .context("Unpacked package too large")?;
    Ok(root.join(relative(name)?))
}

fn extract(
    path: &Path,
    directory: bool,
    source: &mut impl Read,
    expected: u64,
    token: &CancellationToken,
) -> Result<()> {
    if directory {
        return Ok(fs::create_dir_all(path)?);
    }
    fs::create_dir_all(path.parent().context("Invalid extraction destination")?)?;
    let mut output = fs::File::create_new(path)?;
    let mut remaining = expected;
    while remaining > 0 {
        ensure!(!token.is_cancelled(), "Extraction cancelled");
        let bytes = std::io::copy(&mut source.take(remaining.min(1024 * 1024)), &mut output)?;
        ensure!(bytes > 0, "Package truncated");
        remaining -= bytes;
    }
    ensure!(source.read(&mut [0u8; 1])? == 0, "Package size mismatch");
    Ok(())
}

pub(crate) fn tar_gz(root: &Path, reader: impl Read, token: &CancellationToken) -> Result<()> {
    let gzip = flate2::read::GzDecoder::new(reader);
    unpack_tar(root, gzip, token)
}

pub(crate) fn unpack_tar(root: &Path, reader: impl Read, token: &CancellationToken) -> Result<()> {
    let mut tar = tar::Archive::new(reader.take(MAX_CONTENTS + 16 * 1024 * 1024));
    let mut remaining = MAX_CONTENTS;
    for (i, entry) in tar.entries()?.enumerate() {
        ensure!(
            i < 10000 && !token.is_cancelled(),
            "Too many package entries or operation cancelled"
        );
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Links and special files are not supported"
        );
        let size = entry.size();
        let name = std::str::from_utf8(&entry.path_bytes())?.to_owned();
        if kind.is_dir() && matches!(name.as_str(), "." | "./") {
            continue;
        }
        let path = destination(
            root,
            name.strip_prefix("./").unwrap_or(&name),
            size,
            &mut remaining,
        )?;
        extract(&path, kind.is_dir(), &mut entry, size, token)?;
    }
    Ok(())
}

pub(crate) fn zip(root: &Path, reader: impl Read + Seek, token: &CancellationToken) -> Result<()> {
    let mut zip = zip::ZipArchive::new(reader)?;
    ensure!(zip.len() <= 10000, "Too many package entries");
    let mut remaining = MAX_CONTENTS;
    for index in 0..zip.len() {
        ensure!(!token.is_cancelled(), "Extraction cancelled");
        let mut file = zip.by_index(index)?;
        ensure!(
            !file.is_symlink() && file.enclosed_name().is_some(),
            "Invalid package entry"
        );
        let size = file.size();
        if file.is_dir() && file.name() == "./" {
            continue;
        }
        let path = destination(
            root,
            file.name()
                .strip_prefix("./")
                .unwrap_or_else(|| file.name()),
            size,
            &mut remaining,
        )?;
        extract(&path, file.is_dir(), &mut file, size, token)?;
    }
    Ok(())
}

pub(crate) fn executable(path: &Path) -> Result<()> {
    ensure!(path.symlink_metadata()?.is_file(), "Missing executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

pub(crate) fn http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(std::time::Duration::from_secs(12))
        .timeout(std::time::Duration::from_secs(900))
        .read_timeout(std::time::Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::limited(6))
        .user_agent(concat!("T3Code-Rust/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

pub(crate) async fn metadata(http: &reqwest::Client, url: &str) -> Result<String> {
    let mut response = http
        .get(url)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await?
        .error_for_status()?;
    let mut out = vec![];
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            out.len() + chunk.len() <= 4 * 1024 * 1024,
            "Release metadata too large"
        );
        out.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(out)?)
}

pub(crate) async fn download(
    http: &reqwest::Client,
    url: &str,
    target: &Path,
    checksum: Option<&str>,
    expected: Option<u64>,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<String> {
    use sha2::{Digest, Sha256, Sha512};
    use tokio::io::AsyncWriteExt;
    let mut response = http.get(url).send().await?.error_for_status()?;
    let total = response.content_length().or(expected);
    ensure!(
        total.unwrap_or_default() <= MAX_DOWNLOAD && expected.is_none_or(|n| total == Some(n)),
        "Invalid package length"
    );
    let mut file = tokio::fs::File::create_new(target).await?;
    let mut sha = Sha256::new();
    let mut long = checksum.is_some_and(|s| s.len() == 128).then(Sha512::new);
    let mut count = 0;
    let mut last = std::time::Instant::now();
    progress(0, total)?;
    while let Some(chunk) = response.chunk().await? {
        count += chunk.len() as u64;
        ensure!(count <= total.unwrap_or(MAX_DOWNLOAD), "Package too large");
        sha.update(&chunk);
        if let Some(ref mut sha) = long {
            sha.update(&chunk);
        }
        file.write_all(&chunk).await?;
        if last.elapsed().as_millis() >= 100 {
            progress(count, total)?;
            last = std::time::Instant::now();
        }
    }
    file.flush().await?;
    ensure!(
        count > 0 && total.is_none_or(|n| count == n),
        "Incomplete download"
    );
    let sha = format!("{:x}", sha.finalize());
    let sum = long
        .map(|s| format!("{:x}", s.finalize()))
        .unwrap_or_else(|| sha.clone());
    ensure!(
        checksum.is_none_or(|s| sum.eq_ignore_ascii_case(s)),
        "Checksum mismatch"
    );
    progress(count, total)?;
    Ok(sha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn rejects_paths_outside_runtime() {
        for name in [
            "", "..", "-q/../x", "./x", "a/b/./c", "/bin/y", "a//b", "b\\c", "X:dir", "../x",
            "x. /y",
        ] {
            assert!(relative(name).is_err(), "{name}");
        }
        assert_eq!(relative("bin/codex").unwrap(), "bin/codex");
    }
    #[test]
    fn unpacking_rejects_links_and_cancelled_jobs() {
        let root = tempfile::tempdir().unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            Default::default(),
        ));
        let mut h = tar::Header::new_gnu();
        h.set_size(3);
        h.set_mode(0o4777);
        tar.append_data(&mut h, "bin/tool", Cursor::new("cli"))
            .unwrap();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        tar.append_link(&mut h, "bin/link", "../out").unwrap();
        let gzip = tar.into_inner().unwrap().finish().unwrap();
        let token = CancellationToken::new();
        assert!(tar_gz(root.path(), &gzip[..], &token).is_err());
        assert_eq!(fs::read(root.path().join("bin/tool")).unwrap(), b"cli");
        assert!(!root.path().join("bin/link").is_symlink());
        let second = tempfile::tempdir().unwrap();
        token.cancel();
        assert!(tar_gz(second.path(), &gzip[..], &token).is_err());
        assert!(!second.path().join("bin").exists());
    }
}
