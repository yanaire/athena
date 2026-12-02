use super::policy::{ExecutionPolicy, Platform, ResourceLimits, WorkerPolicy};
use super::{catalog, process, read_local_file, Artifact, Execution, ExecutionReceipt, Outcome};
use crate::{digest, http_mcp::schema, io_error};
use athena_core::{
    engineering::{Environment, RuntimeKind, Verification},
    EngineError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const SHARED_SIGNAL: &[u8] = include_bytes!("python/signal.py");
const SHARED_IRIS: &[u8] = include_bytes!("python/iris.py");
const PROFILE: &str = "athena-python-profile.json";
const MAX_OUTPUT: usize = 8 << 20;
const MAX_STREAM: usize = 256 << 10;

pub(super) fn shared_digest() -> String {
    digest(&[SHARED_SIGNAL, SHARED_IRIS].concat())
}

#[derive(Clone, Copy)]
pub(super) struct Package {
    pub lock: &'static str,
    pub worker: &'static [u8],
    pub modules: &'static [&'static str],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PythonEnvironment {
    python: String,
    architecture: String,
    policy: String,
    packages: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Probe {
    environment: PythonEnvironment,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Profile {
    plugin_sha256: String,
    lock_sha256: String,
    executable_sha256: String,
    environment: PythonEnvironment,
}

#[derive(Deserialize)]
struct Measurement {
    metric: String,
    actual: f64,
    expected: f64,
    #[serde(rename = "absoluteTolerance")]
    tolerance: f64,
}

#[derive(Deserialize)]
struct Response {
    environment: PythonEnvironment,
    data: Value,
    checks: Vec<Measurement>,
}

pub(super) struct Installed {
    python: PathBuf,
    profile: Profile,
    _lease: File,
}

fn error(code: &'static str, message: &str) -> EngineError {
    EngineError::new(code, message)
}

pub(super) fn supported() -> bool {
    matches!(std::env::consts::ARCH, "x86_64" | "aarch64")
        && (cfg!(target_os = "linux") && Path::new("/usr/bin/bwrap").is_file()
            || cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file())
}

fn environment_error() -> EngineError {
    error(
        "engineering_environment_changed",
        "The managed Python environment differs from its verified profile.",
    )
}

fn python_path(root: &Path) -> PathBuf {
    root.join("bin/python")
}

pub(super) fn digest_file(path: &Path) -> Result<String, EngineError> {
    let mut file = File::open(path)
        .map_err(|_| environment_error())?
        .take((256 << 20) + 1);
    let mut hash = Sha256::new();
    let size = io::copy(&mut file, &mut hash).map_err(|_| environment_error())?;
    if size == 0 || size > 256 << 20 {
        return Err(environment_error());
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) async fn verify_executable(
    path: &Path,
    expected: &str,
    cancel: &CancellationToken,
) -> Result<(), EngineError> {
    let path = path.to_owned();
    let expected = expected.to_owned();
    let verify = tokio::task::spawn_blocking(move || {
        if digest_file(&path)? != expected {
            return Err(environment_error());
        }
        Ok(())
    });
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(crate::cancelled()),
        result = verify => result.map_err(|_| environment_error())?,
    }
}

pub(super) fn private_directory(path: &Path, create: bool) -> Result<(), EngineError> {
    if create {
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        match builder.create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_error(e)),
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if !metadata.is_dir() {
        return Err(environment_error());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != rustix::process::geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
            return Err(environment_error());
        }
    }
    Ok(())
}

pub(super) fn lease(root: &Path, pin: &str, write: bool) -> Result<File, EngineError> {
    let lock = root.join(format!(".{pin}.lock"));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)
        .map_err(io_error)?;
    let result = if write {
        file.try_lock()
    } else {
        file.try_lock_shared()
    };
    result.map_err(|_| {
        error(
            "engineering_environment_busy",
            "Another operation owns this managed environment.",
        )
    })?;
    Ok(file)
}

pub(super) fn locate(
    root: &Path,
    pin: &str,
    package: Package,
) -> Result<Option<Installed>, EngineError> {
    let path = root.join(pin);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(e)),
        Ok(_) => {}
    }
    private_directory(root, false)?;
    let lease = lease(root, pin, false)?;
    let (python, profile) = profile(&path, pin, package)?;
    Ok(Some(Installed {
        python,
        profile,
        _lease: lease,
    }))
}

fn profile(path: &Path, pin: &str, package: Package) -> Result<(PathBuf, Profile), EngineError> {
    private_directory(path, false)?;
    let profile: Profile = serde_json::from_slice(&read_local_file(path, PROFILE, MAX_STREAM)?)
        .map_err(|_| environment_error())?;
    let python = python_path(path);
    let metadata = fs::symlink_metadata(&python).map_err(io_error)?;
    if !metadata.is_file()
        || profile.plugin_sha256 != pin
        || profile.lock_sha256 != digest(package.lock.as_bytes())
        || profile.executable_sha256 != digest_file(&python)?
    {
        return Err(environment_error());
    }
    Ok((python, profile))
}

impl Installed {
    pub(super) async fn verify_packages(
        &self,
        package: Package,
        expected: &BTreeMap<String, String>,
        cancel: &CancellationToken,
    ) -> Result<(), EngineError> {
        let observed = probe(&self.python, package, cancel).await?;
        if observed != self.profile.environment
            || !expected
                .iter()
                .all(|(name, version)| observed.packages.get(name) == Some(version))
        {
            return Err(environment_error());
        }
        verify_executable(&self.python, &self.profile.executable_sha256, cancel).await
    }

    pub(super) fn environment(&self) -> Environment {
        let data = &self.profile.environment;
        Environment {
            runtime: RuntimeKind::ManagedPython,
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            backend: "cpu".into(),
            process_policy: data.policy.clone(),
            executable_version: data.python.clone(),
            executable_sha256: self.profile.executable_sha256.clone(),
            packages: data.packages.clone(),
        }
    }
}

fn worker_parent() -> u32 {
    // Bubblewrap supervises and reaps the worker as PID 1 in its namespace.
    if cfg!(target_os = "linux") {
        1
    } else {
        std::process::id()
    }
}

fn worker_command(python: &Path, work: &Path) -> Result<Command, EngineError> {
    let mut command = if cfg!(target_os = "macos") {
        process::macos_command(python, work)?
    } else {
        process::linux_command(python, work)?
    };
    command
        .env("MPLBACKEND", "Agg")
        .env("MPLCONFIGDIR", work)
        .env("OPENBLAS_NUM_THREADS", "1")
        .env("BLIS_NUM_THREADS", "1")
        .env("OMP_NUM_THREADS", "1")
        .env("MKL_NUM_THREADS", "1")
        .env("POLARS_MAX_THREADS", "1")
        .env("NUMEXPR_NUM_THREADS", "1")
        .args(["-I", "-S", "-B", "bootstrap.py"])
        .arg(
            python
                .parent()
                .and_then(Path::parent)
                .expect("managed environment root"),
        );
    Ok(command)
}

fn worker_workspace() -> Result<tempfile::TempDir, EngineError> {
    let work = tempfile::Builder::new()
        .prefix("athena-engineering-")
        .tempdir()
        .map_err(io_error)?;
    fs::write(work.path().join("bootstrap.py"), catalog::PYTHON_BOOTSTRAP).map_err(io_error)?;
    Ok(work)
}

fn report<T: serde::de::DeserializeOwned>(
    code: Option<i32>,
    stdout: &[u8],
) -> Result<T, EngineError> {
    let failure = || {
        error(
            "engineering_worker_failed",
            "The bounded plugin process did not return a valid result.",
        )
    };
    if code != Some(0) {
        return Err(failure());
    }
    let mut lines = std::str::from_utf8(stdout)
        .map_err(|_| failure())?
        .lines()
        .filter_map(|line| line.strip_prefix("ATHENA_RESULT "));
    let response =
        serde_json::from_str(lines.next().ok_or_else(failure)?).map_err(|_| failure())?;
    if lines.next().is_some() {
        return Err(failure());
    }
    Ok(response)
}

async fn probe(
    python: &Path,
    package: Package,
    cancel: &CancellationToken,
) -> Result<PythonEnvironment, EngineError> {
    let work = worker_workspace()?;
    let mut command = worker_command(python, work.path())?;
    command
        .args(["probe", &worker_parent().to_string(), "45", "3072"])
        .args(package.modules);
    let output = process::run(&mut command, Duration::from_secs(50), MAX_STREAM, cancel).await?;
    let probe: Probe = report(output.code, &output.stdout).map_err(|_| {
        error(
            "engineering_dependency_probe",
            "Could not import the pinned Python packages or establish the platform process policy.",
        )
    })?;
    let machine = match probe.environment.architecture.as_str() {
        "arm64" => "aarch64",
        machine => machine,
    };
    if machine != std::env::consts::ARCH {
        return Err(error(
            "engineering_python_architecture",
            "Use a native CPython build for this platform architecture.",
        ));
    }
    Ok(probe.environment)
}

pub(super) async fn install(
    root: &Path,
    pin: &str,
    package: Package,
    python: &Path,
    cancel: &CancellationToken,
) -> Result<Environment, EngineError> {
    if !supported() {
        return Err(error(
            "engineering_platform",
            "The managed Python process policy is unavailable on this platform.",
        ));
    }
    if let Some(installed) = locate(root, pin, package)? {
        return Ok(installed.environment());
    }
    private_directory(root, true)?;
    let _lock = lease(root, pin, true)?;
    let target = root.join(pin);
    if target.exists() {
        let (python, profile) = profile(&target, pin, package)?;
        return Ok(Installed {
            python,
            profile,
            _lease: _lock,
        }
        .environment());
    }
    let executable = fs::canonicalize(python).map_err(|_| {
        error(
            "engineering_python_missing",
            "Choose an installed native CPython 3.12 executable.",
        )
    })?;
    if !executable.is_file() {
        return Err(error(
            "engineering_python_missing",
            "Choose an installed native CPython 3.12 executable.",
        ));
    }
    let work = worker_workspace()?;
    let mut check = process::command(&executable, work.path());
    check.args(["-I", "-c", "import platform,sys; sys.exit(0 if platform.python_implementation() == 'CPython' and sys.version_info[:2] == (3,12) else 1)"]);
    if process::run(&mut check, Duration::from_secs(5), MAX_STREAM, cancel)
        .await?
        .code
        != Some(0)
    {
        return Err(error(
            "engineering_python_version",
            "The executable must be native CPython 3.12.",
        ));
    }

    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(root)
        .map_err(io_error)?;
    let mut create = process::command(&executable, work.path());
    create
        .args(["-I", "-m", "venv", "--copies"])
        .arg(stage.path());
    let install_failed = || {
        error("engineering_install_failed", "The pinned wheel environment could not be prepared. Check interpreter, network and platform wheel availability.")
    };
    if process::run(&mut create, Duration::from_secs(90), MAX_STREAM, cancel)
        .await?
        .code
        != Some(0)
    {
        return Err(install_failed());
    }
    let lock = work.path().join("requirements.lock");
    fs::write(&lock, package.lock).map_err(io_error)?;
    let python = python_path(stage.path());
    let mut pip = process::command(&python, work.path());
    // Only the installer receives the host's transport configuration. Workers are offline.
    for name in [
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "https_proxy",
        "http_proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "REQUESTS_CA_BUNDLE",
    ] {
        if let Some(value) = std::env::var_os(name) {
            pip.env(name, value);
        }
    }
    pip.env("PIP_CONFIG_FILE", "/dev/null")
        .args([
            "-I",
            "-m",
            "pip",
            "--isolated",
            "--disable-pip-version-check",
            "install",
            "--index-url",
            "https://pypi.org/simple",
            "--no-input",
            "--no-cache-dir",
            "--only-binary",
            ":all:",
            "--require-hashes",
            "--no-deps",
            "-r",
        ])
        .arg(&lock);
    if process::run(&mut pip, Duration::from_secs(600), 1 << 20, cancel)
        .await?
        .code
        != Some(0)
    {
        return Err(install_failed());
    }
    let mut verify = process::command(&python, work.path());
    verify.env("PIP_CONFIG_FILE", "/dev/null").args([
        "-I",
        "-m",
        "pip",
        "--isolated",
        "--disable-pip-version-check",
        "check",
    ]);
    if process::run(&mut verify, Duration::from_secs(30), MAX_STREAM, cancel)
        .await?
        .code
        != Some(0)
    {
        return Err(install_failed());
    }
    let environment = probe(&python, package, cancel).await?;
    let profile = Profile {
        plugin_sha256: pin.into(),
        lock_sha256: digest(package.lock.as_bytes()),
        executable_sha256: digest_file(&python)?,
        environment,
    };
    let mut marker = File::create(stage.path().join(PROFILE)).map_err(io_error)?;
    let bytes = serde_json::to_vec(&profile).map_err(|_| environment_error())?;
    marker
        .write_all(&bytes)
        .and_then(|()| marker.sync_all())
        .map_err(io_error)?;
    if cancel.is_cancelled() {
        return Err(crate::cancelled());
    }
    fs::rename(stage.path(), &target).map_err(io_error)?;
    let installed = Installed {
        python: python_path(&target),
        profile,
        _lease: _lock,
    };
    Ok(installed.environment())
}

pub(super) fn remove(root: &Path, pin: &str) -> Result<bool, EngineError> {
    let target = root.join(pin);
    if !target.exists() {
        return Ok(false);
    }
    private_directory(root, false)?;
    let _lock = lease(root, pin, true)?;
    private_directory(&target, false)?;
    // Move the complete environment out of the discoverable slot before deleting it.
    let retired = tempfile::Builder::new()
        .prefix(".retired-")
        .tempdir_in(root)
        .map_err(io_error)?;
    fs::rename(target, retired.path().join("environment")).map_err(io_error)?;
    retired.close().map_err(io_error)?;
    Ok(true)
}

pub(super) async fn execute(
    installed: &Installed,
    package: Package,
    request: Execution<'_>,
    receipt: &mut Option<ExecutionReceipt>,
) -> Result<Outcome, EngineError> {
    let Execution {
        tool,
        parameters,
        input,
        timeout: deadline,
        cancel,
    } = request;
    verify_executable(
        &installed.python,
        &installed.profile.executable_sha256,
        cancel,
    )
    .await?;
    let work = worker_workspace()?;
    let root = work.path();
    fs::write(root.join("recipe.py"), package.worker).map_err(io_error)?;
    fs::write(root.join("signal.py"), SHARED_SIGNAL).map_err(io_error)?;
    fs::write(root.join("iris.py"), SHARED_IRIS).map_err(io_error)?;
    fs::write(
        root.join("request.json"),
        json!({"tool":tool.id,"parameters":parameters}).to_string(),
    )
    .map_err(io_error)?;
    if let Some(input) = input {
        fs::write(root.join("input"), input).map_err(io_error)?;
    }
    let mut command = worker_command(&installed.python, root)?;
    command.args([
        "run",
        &worker_parent().to_string(),
        &deadline.as_secs().max(1).to_string(),
        &tool.resources.memory_mib.to_string(),
    ]);
    let policy = ExecutionPolicy::for_platform(
        Platform::host(),
        WorkerPolicy::ManagedPython {
            cpu_seconds: deadline.as_secs().max(1) + 1,
            memory_mib: tool.resources.memory_mib.into(),
        },
        ResourceLimits {
            timeout: deadline,
            max_stream_bytes: MAX_STREAM,
        },
    );
    let output = process::run_tool(&mut command, &installed.python, &tool.id, policy, cancel)
        .await?
        .record(receipt)?;
    let result: Response = report(output.receipt.exit_code, &output.stdout)?;
    if result.environment != installed.profile.environment {
        return Err(environment_error());
    }
    verify_executable(
        &installed.python,
        &installed.profile.executable_sha256,
        cancel,
    )
    .await?;
    if !schema::matches(&tool.output_schema, &result.data)?
        || result.checks.is_empty()
        || result.checks.len() > 32
    {
        return Err(error(
            "engineering_invalid_result",
            "The result did not satisfy the tool's output contract.",
        ));
    }
    let verification = result
        .checks
        .into_iter()
        .map(|c| {
            let passed = !c.metric.is_empty()
                && c.metric.len() <= 128
                && c.metric.chars().all(|c| !c.is_control())
                && c.actual.is_finite()
                && c.expected.is_finite()
                && c.tolerance.is_finite()
                && c.tolerance >= 0.0
                && (c.actual - c.expected).abs() <= c.tolerance;
            Verification {
                metric: c.metric,
                actual: c.actual,
                expected: c.expected,
                absolute_tolerance: c.tolerance,
                passed,
            }
        })
        .collect();
    let files = tool
        .outputs
        .iter()
        .map(|file| {
            let bytes = read_local_file(root, &file.name, MAX_OUTPUT)?;
            let valid = match file.media_type.as_str() {
                "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                "model/step" => bytes.starts_with(b"ISO-10303-21;"),
                "model/stl" => bytes.get(80..84).is_some_and(|count| {
                    let count =
                        u32::from_le_bytes(count.try_into().expect("four-byte triangle count"))
                            as u64;
                    count > 0 && count * 50 + 84 == bytes.len() as u64
                }),
                "application/x-gmsh" => bytes.starts_with(b"$MeshFormat\n"),
                "application/vnd.vtk" => {
                    bytes.starts_with(b"<?xml") && bytes.windows(9).any(|tag| tag == b"<VTKFile ")
                }
                "application/json" => serde_json::from_slice::<Value>(&bytes).is_ok(),
                "text/csv" => std::str::from_utf8(&bytes).is_ok(),
                _ => false,
            };
            if !valid {
                return Err(error(
                    "engineering_invalid_artifact",
                    "A plugin output did not match its declared media type.",
                ));
            }
            Ok(Artifact {
                file: file.clone(),
                bytes,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Outcome {
        data: result.data,
        verification,
        files,
        log: output.log(),
        receipt: output.receipt,
    })
}
