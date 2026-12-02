//! Registration and bounded launching of approved, identified local binaries.
use super::policy::{ExecutionPolicy, Platform, ResourceLimits, WorkerPolicy};
use super::{managed, process, read_local_file, Execution, ExecutionReceipt, Outcome};
use crate::io_error;
use athena_core::{
    engineering::{Environment, RuntimeKind},
    EngineError,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize)]
struct Profile {
    program: PathBuf,
    kind: Program,
    environment: Environment,
}

pub(super) struct Installed {
    profile: Profile,
    _lease: File,
}

pub(super) fn supported() -> bool {
    (cfg!(target_os = "linux")
        && Path::new("/usr/bin/prlimit").is_file()
        && Path::new("/usr/bin/bwrap").is_file())
        || (cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Program {
    Ngspice,
    KiCad,
}

fn unavailable() -> EngineError {
    EngineError::new(
        "engineering_executable_missing",
        "Register the installed executable for this workspace.",
    )
}

fn record(pin: &str) -> String {
    format!("{pin}.executable.json")
}

pub(super) fn locate(
    root: &Path,
    pin: &str,
    kind: Program,
) -> Result<Option<Installed>, EngineError> {
    let name = record(pin);
    match root.join(&name).symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
        Ok(_) => {}
    }
    managed::private_directory(root, false)?;
    let lease = managed::lease(root, pin, false)?;
    let profile: Profile = serde_json::from_slice(&read_local_file(root, &name, 16 << 10)?)
        .map_err(|_| unavailable())?;
    if profile.kind != kind
        || !profile.program.is_absolute()
        || managed::digest_file(&profile.program)? != profile.environment.executable_sha256
    {
        return Err(EngineError::new(
            "engineering_environment_changed",
            "The registered executable has changed.",
        ));
    }
    Ok(Some(Installed {
        profile,
        _lease: lease,
    }))
}

fn command(program: &Path, work: &Path) -> Result<tokio::process::Command, EngineError> {
    let mut command = if cfg!(target_os = "linux") {
        let mut command = process::linux_command(Path::new("/usr/bin/prlimit"), work)?;
        command
            .args([
                "--as=1073741824",
                "--cpu=20",
                "--fsize=8388608",
                "--core=0",
                "--",
            ])
            .arg(program);
        command
    } else {
        process::macos_command(program, work)?
    };
    command.env("LC_ALL", "C");
    Ok(command)
}

pub(super) async fn install(
    root: &Path,
    pin: &str,
    kind: Program,
    program: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<Environment, EngineError> {
    if !supported() {
        return Err(unavailable());
    }
    if let Some(current) = locate(root, pin, kind)? {
        if program.is_none_or(|path| {
            path.canonicalize()
                .is_ok_and(|path| path == current.profile.program)
        }) {
            return Ok(current.environment());
        }
        return Err(EngineError::new(
            "engineering_environment_exists",
            "Remove the registered executable before selecting another.",
        ));
    }
    let candidate = program
        .map(Path::to_path_buf)
        .or_else(|| kind.system_executable())
        .ok_or_else(unavailable)?;
    let program = candidate.canonicalize().map_err(|_| unavailable())?;
    if !program.is_file() {
        return Err(unavailable());
    }
    managed::private_directory(root, true)?;
    let _lease = managed::lease(root, pin, true)?;
    if root.join(record(pin)).exists() {
        return Err(EngineError::new(
            "engineering_environment_exists",
            "The executable has already been registered.",
        ));
    }
    let work = tempfile::tempdir().map_err(io_error)?;
    let output = process::run(
        command(&program, work.path())?.arg(kind.version_argument()),
        Duration::from_secs(5),
        32 << 10,
        cancel,
    )
    .await?;
    let version = kind.observed_version(&output)?;
    let environment = Environment {
        runtime: RuntimeKind::LocalProcess,
        platform: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        backend: "cpu".into(),
        process_policy: if cfg!(target_os = "linux") {
            "bubblewrap_read_only_host_prlimit"
        } else {
            "fixed_arguments_macos_sandbox_exec"
        }
        .into(),
        executable_version: version,
        executable_sha256: managed::digest_file(&program)?,
        packages: Default::default(),
    };
    let profile = Profile {
        program,
        kind,
        environment: environment.clone(),
    };
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(io_error)?;
    serde_json::to_writer(&mut file, &profile).map_err(|_| unavailable())?;
    file.flush()
        .and_then(|()| file.as_file().sync_all())
        .map_err(io_error)?;
    file.persist_noclobber(root.join(record(pin)))
        .map_err(|e| io_error(e.error))?;
    Ok(environment)
}

pub(super) fn remove(root: &Path, pin: &str) -> Result<bool, EngineError> {
    let file = root.join(record(pin));
    if !file.exists() {
        return Ok(false);
    }
    managed::private_directory(root, false)?;
    let _lease = managed::lease(root, pin, true)?;
    fs::remove_file(file).map_err(io_error)?;
    Ok(true)
}

impl Program {
    pub(super) fn system_executable(self) -> Option<PathBuf> {
        match self {
            Self::Ngspice => crate::engineering::installed(),
            Self::KiCad => [
                "/usr/bin/kicad-cli",
                "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file()),
        }
    }

    fn observed_version(self, output: &process::Output) -> Result<String, EngineError> {
        let stdout = std::str::from_utf8(&output.stdout).map_err(|_| unavailable())?;
        self.version(stdout)
            .filter(|_| output.code == Some(0))
            .ok_or_else(unavailable)
    }

    fn version_argument(self) -> &'static str {
        match self {
            Self::Ngspice => "--version",
            Self::KiCad => "version",
        }
    }

    fn version(self, stdout: &str) -> Option<String> {
        let result = match self {
            Self::Ngspice => stdout
                .lines()
                .find_map(|line| line.split_once("ngspice-"))
                .and_then(|(_, tail)| tail.split_whitespace().next()),
            Self::KiCad => Some(stdout.trim()),
        }?;
        if result.is_empty()
            || result.len() > 24
            || !result.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        {
            return None;
        }
        Some(match self {
            Self::Ngspice => format!("ngspice-{result}"),
            Self::KiCad => result.to_owned(),
        })
    }
}

impl Installed {
    pub(super) fn environment(&self) -> Environment {
        self.profile.environment.clone()
    }

    pub(super) async fn probe(&self, cancel: &CancellationToken) -> Result<(), EngineError> {
        let profile = &self.profile;
        let work = tempfile::tempdir().map_err(io_error)?;
        let output = process::run(
            command(&profile.program, work.path())?.arg(profile.kind.version_argument()),
            Duration::from_secs(5),
            32 << 10,
            cancel,
        )
        .await?;
        if profile.kind.observed_version(&output)? != profile.environment.executable_version
            || profile.environment.platform != std::env::consts::OS
            || profile.environment.architecture != std::env::consts::ARCH
            || profile.environment.runtime != RuntimeKind::LocalProcess
        {
            return Err(unavailable());
        }
        managed::verify_executable(
            &profile.program,
            &profile.environment.executable_sha256,
            cancel,
        )
        .await
    }

    pub(super) async fn execute(
        &self,
        request: Execution<'_>,
        receipt: &mut Option<ExecutionReceipt>,
    ) -> Result<Outcome, EngineError> {
        match self.profile.kind {
            Program::Ngspice => super::ngspice::execute(self, request, receipt).await,
            Program::KiCad => super::kicad::execute(self, request, receipt).await,
        }
    }

    pub(super) async fn run(
        &self,
        workspace: &Path,
        args: &[&str],
        request: &Execution<'_>,
        receipt: &mut Option<ExecutionReceipt>,
    ) -> Result<process::ProcessOutput, EngineError> {
        let (program, expected) = (
            &self.profile.program,
            &self.profile.environment.executable_sha256,
        );
        managed::verify_executable(program, expected, request.cancel).await?;
        let mut command = command(program, workspace)?;
        command.args(args);
        let policy = ExecutionPolicy::for_platform(
            Platform::host(),
            WorkerPolicy::RegisteredCli,
            ResourceLimits {
                timeout: request.timeout,
                max_stream_bytes: 128 << 10,
            },
        );
        let output = process::run_tool(
            &mut command,
            program,
            &request.tool.id,
            policy,
            request.cancel,
        )
        .await?
        .record(receipt)?;
        managed::verify_executable(program, expected, request.cancel).await?;
        Ok(output)
    }
}
