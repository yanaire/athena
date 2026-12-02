//! Bounded launcher for trusted, host-selected executables.
use super::policy::*;
use crate::{cancelled, digest, io_error, timeout};
use athena_core::{engineering::ProcessLog, EngineError};
use serde::Serialize;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Serialize)]
pub struct ExecutionReceipt {
    pub program: PathBuf,
    pub tool_id: String,
    pub platform: Platform,
    pub isolation_level: PlatformIsolation,
    /// Evidence for the outer process boundary only. In particular a Linux
    /// process group makes no assertion about network or filesystem access.
    pub isolation_verification: PolicyVerification,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u128,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
    /// False if cleanup closed a pipe before observing EOF. Counts and hashes
    /// always cover exactly the captured bytes.
    pub streams_complete: bool,
    pub policy_hash: String,
}

#[derive(Debug)]
pub struct ProcessOutput {
    pub receipt: ExecutionReceipt,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl ProcessOutput {
    pub(super) fn record(
        self,
        receipt: &mut Option<ExecutionReceipt>,
    ) -> Result<Self, EngineError> {
        *receipt = Some(self.receipt.clone());
        check_completion(self.receipt.cancelled, self.receipt.timed_out)?;
        Ok(self)
    }

    pub(super) fn code(&self) -> i32 {
        self.receipt.exit_code.unwrap_or(-1)
    }

    pub(super) fn log(&self) -> ProcessLog {
        ProcessLog {
            stdout_sha256: self.receipt.stdout_sha256.clone(),
            stderr_sha256: self.receipt.stderr_sha256.clone(),
            exit_code: self.code(),
        }
    }
}

fn check_completion(was_cancelled: bool, timed_out: bool) -> Result<(), EngineError> {
    if was_cancelled {
        Err(cancelled())
    } else if timed_out {
        Err(timeout())
    } else {
        Ok(())
    }
}

pub(super) fn command(program: &Path, work: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(work)
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", work)
        .env("XDG_CACHE_HOME", work)
        .env("XDG_CONFIG_HOME", work)
        .env("XDG_DATA_HOME", work)
        .env("TMPDIR", work)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    command
}

const SEATBELT_PROFILE: &str = r#"(version 1)
(allow default)
(deny network*)
(deny file-write*)
(allow file-write* (subpath (param "WORK")))
"#;

pub(super) fn macos_command(program: &Path, work: &Path) -> Result<Command, EngineError> {
    let work = work.canonicalize().map_err(io_error)?;
    let mut parameter = OsString::from("WORK=");
    parameter.push(&work);
    let mut child = command(Path::new("/usr/bin/sandbox-exec"), &work);
    child
        .arg("-D")
        .arg(parameter)
        .arg("-p")
        .arg(SEATBELT_PROFILE)
        .arg(program);
    Ok(child)
}

#[cfg(unix)]
struct ProcessGroup(rustix::process::Pid);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
}

/// Hook for a future safe Windows launcher which assigns the restricted,
/// AppContainer process to a kill-on-close Job Object before resuming it.
/// Tokio kill_on_drop covers the direct child only. Fail closed before spawn.
#[cfg(windows)]
fn configure_windows_job(command: &mut Command) -> Result<(), EngineError> {
    command.kill_on_drop(true);
    Err(EngineError::new(
        "engineering_platform",
        "Windows execution requires a kill-on-close Job Object, Restricted Token and AppContainer.",
    ))
}

#[derive(Default)]
pub(super) struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    spawned: bool,
    timed_out: bool,
    cancelled: bool,
    streams_complete: bool,
}

async fn read_pipe(
    reader: &mut (impl AsyncRead + Unpin),
    bytes: &mut Vec<u8>,
    limit: usize,
) -> Result<(), EngineError> {
    let remaining = limit.saturating_sub(bytes.len()) as u64;
    reader
        .take(remaining.saturating_add(1))
        .read_to_end(bytes)
        .await
        .map_err(io_error)?;
    if bytes.len() > limit {
        return Err(EngineError::new(
            "tool_output_limit",
            "The tool process exceeded a stream limit.",
        ));
    }
    Ok(())
}

async fn capture(
    command: &mut Command,
    limits: ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Output, EngineError> {
    #[cfg(windows)]
    configure_windows_job(command)?;
    let deadline = tokio::time::Instant::now()
        .checked_add(limits.timeout)
        .ok_or_else(|| {
            EngineError::new("engineering_invalid_request", "Invalid process timeout.")
        })?;
    let mut output = Output::default();
    if cancel.is_cancelled() || limits.timeout.is_zero() {
        output.cancelled = cancel.is_cancelled();
        output.timed_out = !output.cancelled;
        output.streams_complete = true;
        return Ok(output);
    }
    let mut child = command.spawn().map_err(io_error)?;
    output.spawned = true;
    #[cfg(unix)]
    let group = ProcessGroup(
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw)
            .expect("live child has a positive pid"),
    );
    let mut stdout = child.stdout.take().expect("configured stdout pipe");
    let mut stderr = child.stderr.take().expect("configured stderr pipe");
    let limit = limits.max_stream_bytes;
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => { output.cancelled = true; Ok(None) }
        _ = tokio::time::sleep_until(deadline) => { output.timed_out = true; Ok(None) }
        result = async {
            tokio::try_join!(read_pipe(&mut stdout, &mut output.stdout, limit), read_pipe(&mut stderr, &mut output.stderr, limit))?;
            output.streams_complete = true;
            child.wait().await.map_err(io_error)
        } => result.map(Some),
    };
    #[cfg(unix)]
    drop(group);
    if let Ok(Some(status)) = result {
        output.code = status.code();
        return Ok(output);
    }
    // Reap the direct child even when pipe collection failed.
    child.start_kill().map_err(io_error)?;
    output.code = child.wait().await.map_err(io_error)?.code();
    result?;
    if !output.streams_complete {
        // A descendant that left the process group could retain an open pipe.
        let drain = async {
            tokio::try_join!(
                read_pipe(&mut stdout, &mut output.stdout, limit),
                read_pipe(&mut stderr, &mut output.stderr, limit)
            )
        };
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(250), drain).await {
            result?;
            output.streams_complete = true;
        }
    }
    Ok(output)
}

/// Installer and probe callers retain their existing error contract.
pub(super) async fn run(
    command: &mut Command,
    deadline: Duration,
    stream_limit: usize,
    cancel: &CancellationToken,
) -> Result<Output, EngineError> {
    let output = capture(
        command,
        ResourceLimits {
            timeout: deadline,
            max_stream_bytes: stream_limit,
        },
        cancel,
    )
    .await?;
    check_completion(output.cancelled, output.timed_out)?;
    Ok(output)
}

pub(super) async fn run_tool(
    command: &mut Command,
    program: &Path,
    tool_id: &str,
    policy: ExecutionPolicy,
    cancel: &CancellationToken,
) -> Result<ProcessOutput, EngineError> {
    let start = Instant::now();
    let output = capture(command, policy.limits, cancel).await?;
    let receipt = ExecutionReceipt {
        program: program.to_owned(),
        tool_id: tool_id.into(),
        platform: policy.platform,
        isolation_level: policy.isolation,
        isolation_verification: if output.spawned
            && policy.isolation == PlatformIsolation::ProcessGroup
        {
            PolicyVerification::Verified
        } else {
            policy.platform.declaration_status()
        },
        exit_code: output.code,
        timed_out: output.timed_out,
        cancelled: output.cancelled,
        duration_ms: start.elapsed().as_millis(),
        stdout_bytes: output.stdout.len(),
        stderr_bytes: output.stderr.len(),
        stdout_sha256: digest(&output.stdout),
        stderr_sha256: digest(&output.stderr),
        streams_complete: output.streams_complete,
        policy_hash: policy.hash(),
    };
    Ok(ProcessOutput {
        receipt,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

/// Execute a trusted, absolute native program with the host's outer launcher.
/// On Linux this supplies group cleanup and a scrubbed environment. Native
/// programs retain the host user's filesystem and network permissions.
pub async fn execute(
    tool_id: &str,
    program: &Path,
    args: &[&str],
    work: &Path,
    limits: ResourceLimits,
    cancel: &CancellationToken,
) -> Result<ProcessOutput, EngineError> {
    if !program.is_absolute() {
        return Err(EngineError::new(
            "engineering_invalid_request",
            "An absolute executable path is required.",
        ));
    }
    let work = work.canonicalize().map_err(io_error)?;
    let platform = Platform::host();
    let mut child = match platform {
        Platform::MacOs => macos_command(program, &work)?,
        Platform::Linux | Platform::Windows => command(program, &work),
        Platform::Other => {
            return Err(EngineError::new(
                "engineering_platform",
                "No native launcher for this platform.",
            ))
        }
    };
    child.args(args);
    run_tool(
        &mut child,
        program,
        tool_id,
        ExecutionPolicy::for_platform(platform, WorkerPolicy::Native, limits),
        cancel,
    )
    .await
}
