//! Vendor metadata is resolved by the host. No client-controlled URL or
//! installer command enters a provider update request.
use super::*;
use crate::archive::metadata;
use reqwest::Client;

pub struct Release {
    pub version: String,
    pub url: String,
    pub sum: String,
    pub bytes: Option<u64>,
    pub target: String,
}

fn platform() -> Result<(&'static str, &'static str)> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        _ => bail!("Unsupported platform"),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => bail!("Unsupported architecture"),
    };
    Ok((os, arch))
}

pub(crate) fn available(driver: &str) -> bool {
    matches!(driver, "codex" | "claudeAgent" | "antigravity") && platform().is_ok()
}

pub(super) fn validate(version: &str) -> Result<&str> {
    ensure!(
        version.len() <= 64 && semver::Version::parse(version)?.build.is_empty(),
        "Invalid release version"
    );
    Ok(version)
}

pub(super) async fn find(
    client: &Client,
    driver: &str,
    requested: Option<&str>,
) -> Result<Release> {
    let (os, arch) = platform()?;
    let musl = os == "linux" && cfg!(target_env = "musl");
    let info = match driver {
        "codex" => {
            let version = if let Some(v) = requested {
                validate(v)?.to_owned()
            } else {
                let latest: Value = serde_json::from_str(
                    &metadata(client, "https://registry.npmjs.org/@openai/codex/latest").await?,
                )?;
                validate(required(&latest, "version")?)?.to_owned()
            };
            let cpu = if arch == "arm64" { "aarch64" } else { "x86_64" };
            let platform = match os {
                "darwin" => "apple-darwin",
                "win32" => "pc-windows-msvc",
                _ => "unknown-linux-musl",
            };
            let target = format!("{cpu}-{platform}");
            let name = format!("codex-package-{target}.tar.gz");
            let base = format!("https://github.com/openai/codex/releases/download/rust-v{version}");
            let list = metadata(client, &format!("{base}/codex-package_SHA256SUMS")).await?;
            let sum = list
                .lines()
                .find_map(|line| {
                    let mut parts = line.split_whitespace();
                    let hex = parts.next()?;
                    (parts.next()?.trim_start_matches('*') == name && parts.next().is_none())
                        .then(|| hex.to_owned())
                })
                .context("No Codex checksum for this release")?;
            Release {
                url: format!("{base}/{name}"),
                target,
                version,
                bytes: None,
                sum,
            }
        }
        "claudeAgent" => {
            let base = "https://downloads.claude.ai/claude-code-releases";
            let version = if let Some(v) = requested {
                validate(v)?.to_owned()
            } else {
                validate(metadata(client, &format!("{base}/latest")).await?.trim())?.to_owned()
            };
            let target = format!("{os}-{arch}{}", if musl { "-musl" } else { "" });
            let manifest: Value = serde_json::from_str(
                &metadata(client, &format!("{base}/{version}/manifest.json")).await?,
            )?;
            let entry = &manifest["platforms"][&target];
            let name = if os == "win32" {
                "claude.exe"
            } else {
                "claude"
            };
            Release {
                url: format!("{base}/{version}/{target}/{name}"),
                target,
                version,
                bytes: entry["size"].as_u64(),
                sum: required(entry, "checksum")?.to_owned(),
            }
        }
        "antigravity" => {
            let base =
                "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
            let platform = if os == "win32" { "windows" } else { os };
            let suffix = if musl { "_musl" } else { "" };
            let target = format!(
                "{platform}_{}{suffix}",
                if arch == "arm64" { "arm64" } else { "amd64" }
            );
            let manifest: Value =
                serde_json::from_str(&metadata(client, &format!("{base}/{target}.json")).await?)?;
            let version = validate(required(&manifest, "version")?)?.to_owned();
            ensure!(
                requested.is_none_or(|v| v == version),
                "Requested Antigravity version unavailable"
            );
            let folder = format!(
                "{platform}-{}{}",
                if arch == "arm64" { "arm" } else { "x64" },
                if musl { "-musl" } else { "" }
            );
            let label = if os == "darwin" { "mac" } else { platform };
            let file = format!(
                "{folder}/cli_{label}_{arch}{suffix}.{}",
                if os == "win32" { "exe" } else { "tar.gz" }
            );
            let url = required(&manifest, "url")?;
            let (build, path) = url
                .strip_prefix(&format!(
                    "https://storage.googleapis.com/antigravity-public/antigravity-cli/{version}-"
                ))
                .and_then(|s| s.split_once('/'))
                .context("Invalid Antigravity release")?;
            ensure!(
                !build.is_empty() && build.bytes().all(|b| b.is_ascii_digit()) && path == file,
                "Invalid Antigravity package"
            );
            Release {
                url: url.to_owned(),
                target,
                version,
                sum: required(&manifest, "sha512")?.to_owned(),
                bytes: None,
            }
        }
        _ => bail!("No automatic installation for this provider"),
    };
    ensure!(
        info.sum.len() == if driver == "antigravity" { 128 } else { 64 }
            && info.sum.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid checksum"
    );
    Ok(info)
}
