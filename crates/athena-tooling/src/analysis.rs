use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use athena_core::EngineError;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

use crate::{cancelled, digest, io_error, timeout};

const MAX_FILE: usize = 1 << 20;
const MAX_SNAPSHOT: usize = 2 << 20;
const MAX_STREAM: usize = 16 << 10;
pub(crate) const READY: &[u8] = b"ATHENA_SANDBOX_READY\n";
pub(crate) const IDENTITY: &str = "athena-sandbox/1 wasmtime/51.0.0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Python,
    QuickJs,
}

impl Language {
    fn helper_arg(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::QuickJs => "node",
        }
    }

    fn wasm_name(self) -> &'static str {
        match self {
            Self::Python => "python.wasm",
            Self::QuickJs => "qjs.wasm",
        }
    }

    fn valid_script(self, name: &str) -> bool {
        match self {
            Self::Python => name.ends_with(".py"),
            Self::QuickJs => name.ends_with(".mjs") || name.ends_with(".js"),
        }
    }
}

pub struct Edition<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
}

pub struct AnalysisJob<'a> {
    /// Installation or staged build directory chosen by a trusted operator.
    pub runtime: &'a Path,
    pub language: Language,
    pub script: Edition<'a>,
    pub inputs: &'a [Edition<'a>],
    pub output: &'a str,
    pub timeout_ms: u64,
}

pub struct AnalysisResult {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub helper: &'static str,
}

#[derive(Deserialize)]
struct Provenance {
    helper: Helper,
    files: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Helper {
    identity: String,
}

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_analysis",
        "Expected bounded approved flat filenames, script, inputs and one new output.",
    )
}

fn unavailable() -> EngineError {
    EngineError::new(
        "analysis_unavailable",
        "The pinned Wasmtime runtime installation is missing or fails its manifest check.",
    )
}

fn guest_error() -> EngineError {
    EngineError::new(
        "analysis_failed",
        "The WASI job failed or did not write its declared output.",
    )
}

fn name(value: &str) -> bool {
    let mut chars = value.bytes();
    value.len() <= 96
        && !value.contains("..")
        && chars.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && chars.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn check_job(job: &AnalysisJob<'_>) -> Result<(), EngineError> {
    if !(1..=30_000).contains(&job.timeout_ms)
        || !name(job.output)
        || !job.language.valid_script(job.script.name)
        || job.inputs.len() > 8
    {
        return Err(invalid());
    }
    let mut names = HashSet::from([job.output]);
    let mut total = 0;
    for edition in std::iter::once(&job.script).chain(job.inputs) {
        if !name(edition.name) || !names.insert(edition.name) || edition.bytes.len() > MAX_FILE {
            return Err(invalid());
        }
        total += edition.bytes.len();
        if total > MAX_SNAPSHOT {
            return Err(invalid());
        }
    }
    if job.script.bytes.is_empty() || std::str::from_utf8(job.script.bytes).is_err() {
        return Err(invalid());
    }
    Ok(())
}

fn file_hash(path: &Path) -> Result<String, EngineError> {
    const MAX_RUNTIME_FILE: u64 = 128 << 20;
    let metadata = fs::symlink_metadata(path).map_err(|_| unavailable())?;
    if !metadata.is_file() || !(1..=MAX_RUNTIME_FILE).contains(&metadata.len()) {
        return Err(unavailable());
    }
    let mut file = File::open(path)
        .map_err(|_| unavailable())?
        .take(MAX_RUNTIME_FILE + 1);
    let mut hash = Sha256::new();
    if std::io::copy(&mut file, &mut hash).map_err(|_| unavailable())? != metadata.len() {
        return Err(unavailable());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn verify_file(path: &Path, pin: &str) -> Result<(), EngineError> {
    if file_hash(path)? != pin {
        return Err(unavailable());
    }
    Ok(())
}

pub(crate) struct InstalledRuntime {
    pub root: PathBuf,
    pub binary: PathBuf,
    pub helper_sha256: String,
    pub guest_sha256: String,
}

pub(crate) async fn installed(
    runtime: &Path,
    language: Language,
) -> Result<InstalledRuntime, EngineError> {
    let runtime = runtime.canonicalize().map_err(|_| unavailable())?;
    let mut manifest = Vec::new();
    File::open(runtime.join("provenance.json"))
        .map_err(|_| unavailable())?
        .take(16385)
        .read_to_end(&mut manifest)
        .map_err(|_| unavailable())?;
    if manifest.len() > 16384 {
        return Err(unavailable());
    }
    let provenance: Provenance = serde_json::from_slice(&manifest).map_err(|_| unavailable())?;
    if provenance.helper.identity != IDENTITY {
        return Err(unavailable());
    }
    let helper_name = if cfg!(windows) {
        "athena-sandbox.exe"
    } else {
        "athena-sandbox"
    };
    let build_hash = provenance
        .files
        .get("athena-sandbox")
        .ok_or_else(unavailable)?;
    let staged = runtime.join(helper_name);
    let (binary, helper_sha256) = match staged.try_exists() {
        Ok(true) => {
            verify_file(&staged, build_hash)?;
            (staged, build_hash.clone())
        }
        Ok(false) => packaged_helper(&runtime, build_hash).await?,
        Err(_) => return Err(unavailable()),
    };
    let wasm = language.wasm_name();
    let guest_sha256 = provenance.files.get(wasm).ok_or_else(unavailable)?;
    verify_file(&runtime.join(wasm), guest_sha256)?;
    Ok(InstalledRuntime {
        root: runtime,
        binary,
        helper_sha256,
        guest_sha256: guest_sha256.clone(),
    })
}

#[cfg(target_os = "macos")]
async fn packaged_helper(
    runtime: &Path,
    _build_hash: &str,
) -> Result<(PathBuf, String), EngineError> {
    let app = runtime.ancestors().nth(4).ok_or_else(unavailable)?;
    if app.extension().and_then(|e| e.to_str()) != Some("app")
        || app.join("Contents/Resources/host/analysis-runtime") != runtime
    {
        return Err(unavailable());
    }
    let binary = app.join("Contents/MacOS/athena-sandbox");
    // The sealed bundle authenticates the final signed Mach-O. Its build-input
    // digest predates codesigning, so record the digest of the executed bytes.
    // Check nested code separately: applying the app identifier to every
    // subcomponent would incorrectly require the helper to have the main ID.
    for args in [
        &["--verify","--deep","--strict"][..],
        &["--verify","--strict","-R=identifier \"com.athena.desktop\" or identifier \"com.athena.desktop.local-chatgpt\""][..],
    ] {
        let mut verifier = Command::new("/usr/bin/codesign");
        verifier.args(args).arg(app).env_clear().stdin(Stdio::null())
            .stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        let status = tokio::time::timeout(Duration::from_secs(10), verifier.status()).await
            .map_err(|_| timeout())?.map_err(|_| unavailable())?;
        if !status.success() { return Err(unavailable()); }
    }
    let actual_hash = file_hash(&binary)?;
    Ok((binary, actual_hash))
}

#[cfg(target_os = "windows")]
async fn packaged_helper(
    runtime: &Path,
    build_hash: &str,
) -> Result<(PathBuf, String), EngineError> {
    let install = runtime.ancestors().nth(2).ok_or_else(unavailable)?;
    if install.join("host/analysis-runtime") != runtime {
        return Err(unavailable());
    }
    let binary = install.join("athena-sandbox.exe");
    verify_file(&binary, build_hash)?;
    Ok((binary, build_hash.to_owned()))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
async fn packaged_helper(_: &Path, _: &str) -> Result<(PathBuf, String), EngineError> {
    Err(unavailable())
}

pub(crate) async fn bounded_stream(
    stream: impl AsyncRead + Unpin,
    cap: usize,
) -> Result<Vec<u8>, EngineError> {
    let mut output = Vec::new();
    stream
        .take(cap as u64 + 1)
        .read_to_end(&mut output)
        .await
        .map_err(io_error)?;
    if output.len() > cap {
        return Err(EngineError::new(
            "tool_output_limit",
            "The tool process exceeded a stream limit.",
        ));
    }
    Ok(output)
}

/// Stage an exact, read-only snapshot and run the shipped offline WASI helper.
/// Return only the validated fresh output bytes after helper exit.
pub async fn run_analysis(
    job: AnalysisJob<'_>,
    cancel: CancellationToken,
) -> Result<AnalysisResult, EngineError> {
    check_job(&job)?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let InstalledRuntime {
        root: runtime,
        binary,
        ..
    } = installed(job.runtime, job.language).await?;
    let work = tempfile::Builder::new()
        .prefix("athena-wasi-")
        .tempdir()
        .map_err(io_error)?;
    let input_dir = work.path().join("workspace");
    let output_dir = work.path().join("outputs");
    fs::create_dir(&input_dir).map_err(io_error)?;
    fs::create_dir(&output_dir).map_err(io_error)?;
    for edition in std::iter::once(&job.script).chain(job.inputs) {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(input_dir.join(edition.name))
            .and_then(|mut file| file.write_all(edition.bytes))
            .map_err(io_error)?;
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let mut child = Command::new(binary)
        .arg(runtime)
        .args([
            job.language.helper_arg(),
            &job.timeout_ms.to_string(),
            job.script.name,
            job.output,
            "--",
        ])
        .current_dir(work.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| unavailable())?;
    // Helper stdin is a host-only liveness pipe. Keep it open during wait.
    let liveness = child.stdin.take().ok_or_else(guest_error)?;
    let stdout = child.stdout.take().ok_or_else(guest_error)?;
    let stderr = child.stderr.take().ok_or_else(guest_error)?;
    let deadline = Duration::from_millis(32_000 + job.timeout_ms);
    let job_outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        result = tokio::time::timeout(deadline, async {
            tokio::try_join!(
                async { child.wait().await.map_err(io_error) },
                bounded_stream(stdout, READY.len() + MAX_STREAM),
                bounded_stream(stderr, MAX_STREAM),
            )
        }) => result.map_err(|_| timeout()).and_then(|result| result),
    };
    drop(liveness);
    let (status, stdout, _) = match job_outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = child.kill().await;
            return Err(error);
        }
    };
    if status.code() == Some(124) {
        return Err(timeout());
    }
    if !status.success() || !stdout.starts_with(READY) {
        return Err(guest_error());
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let path = output_dir.join(job.output);
    let metadata = fs::symlink_metadata(&path).map_err(|_| guest_error())?;
    if !metadata.is_file()
        || metadata.len() > MAX_FILE as u64
        || fs::read_dir(&output_dir).map_err(io_error)?.count() != 1
    {
        return Err(guest_error());
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(io_error)?
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > MAX_FILE {
        return Err(guest_error());
    }
    Ok(AnalysisResult {
        sha256: digest(&bytes),
        bytes,
        helper: IDENTITY,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_declared_files_and_rejects_outside_paths_before_launch() {
        let edition = |name| Edition {
            name,
            bytes: b"data",
        };
        let inputs = [edition("source.csv")];
        let mut job = AnalysisJob {
            runtime: Path::new("/path/from/operator"),
            language: Language::Python,
            script: edition("program.py"),
            inputs: &inputs,
            output: "result.json",
            timeout_ms: 1000,
        };
        assert!(check_job(&job).is_ok());
        for output in ["../x", "C:\\x", "source.csv", "program.py", "/outside/x"] {
            job.output = output;
            assert_eq!(check_job(&job).unwrap_err().code, "invalid_analysis");
        }
    }
}
