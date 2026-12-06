//! Bounded launcher for trusted, host-selected executables.
use super::policy::*;
use crate::{cancelled, digest, io_error, timeout};
use athena_core::{engineering::ProcessLog, EngineError};
use std::{
    ffi::OsString,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

pub use athena_core::engineering::process::ExecutionReceipt;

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

/// Keep the host filesystem read-only, isolate PIDs (including detached
/// descendants), and expose just the canonical staging directory for writes.
pub(super) fn linux_command(program: &Path, work: &Path) -> Result<Command, EngineError> {
    let work = work.canonicalize().map_err(io_error)?;
    if work.parent().is_none() || !work.is_dir() {
        return Err(EngineError::new(
            "engineering_invalid_request",
            "A staging directory is required.",
        ));
    }
    let mut child = command(Path::new("/usr/bin/bwrap"), &work);
    child
        .args([
            "--die-with-parent",
            "--unshare-user",
            "--disable-userns",
            "--unshare-pid",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
        ])
        .arg(&work)
        .arg(&work)
        .arg("--chdir")
        .arg(&work)
        .args(["--", "/usr/bin/env", "-u", "PWD", "--"])
        .arg(program);
    Ok(child)
}

/// An installed bubblewrap may still be unable to create the required namespaces.
pub(super) fn bubblewrap_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        if !Path::new("/usr/bin/bwrap").is_file() {
            return false;
        }
        let Ok(work) = tempfile::tempdir() else {
            return false;
        };
        linux_command(Path::new("/bin/true"), work.path()).is_ok_and(|probe| {
            probe
                .into_std()
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
    })
}

#[cfg(windows)]
#[path = "windows.rs"]
mod windows;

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

/// Exercise the exact embedded profile in disposable sibling directories before
/// allowing a Seatbelt worker to run. Cache successful checks on this host only.
#[cfg(target_os = "macos")]
async fn verify_seatbelt(cancel: &CancellationToken) -> Result<(), EngineError> {
    static VERIFIED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    VERIFIED
        .get_or_try_init(|| async {
            let root = tempfile::tempdir().map_err(io_error)?;
            let work = root.path().join("work");
            std::fs::create_dir(&work).map_err(io_error)?;
            std::fs::write(root.path().join("outside"), b"original").map_err(io_error)?;
            std::os::unix::fs::symlink(root.path(), work.join("link")).map_err(io_error)?;
            let mut probe = macos_command(Path::new("/bin/sh"), &work)?;
            probe.args(["-c", "echo ok > inside && ! (echo leak > link/outside)"]);
            let out = capture(
                &mut probe,
                ResourceLimits {
                    timeout: Duration::from_secs(3),
                    max_stream_bytes: 4096,
                },
                cancel,
            )
            .await?;
            check_completion(out.cancelled, out.timed_out)?;
            if out.code != Some(0)
                || std::fs::read(work.join("inside")).map_err(io_error)? != b"ok\n"
                || std::fs::read(root.path().join("outside")).map_err(io_error)? != b"original"
            {
                return Err(EngineError::new(
                    "engineering_platform",
                    "Seatbelt failed its workspace boundary check.",
                ));
            }
            Ok(())
        })
        .await
        .copied()
}

#[cfg(unix)]
struct ProcessGroup(rustix::process::Pid);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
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

// Darwin creates pipes before setting close-on-exec. Serialize spawns through
// capture so sibling launches cannot inherit each other's pipe descriptors.
#[cfg(target_os = "macos")]
static SPAWN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn capture(
    command: &mut Command,
    limits: ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Output, EngineError> {
    #[cfg(windows)]
    windows::require_helper_command(command)?;
    let deadline = tokio::time::Instant::now()
        .checked_add(limits.timeout)
        .ok_or_else(|| {
            EngineError::new("engineering_invalid_request", "Invalid process timeout.")
        })?;
    let mut output = Output::default();
    let launch_expired = || cancel.is_cancelled() || tokio::time::Instant::now() >= deadline;
    #[cfg(target_os = "macos")]
    let spawn_guard = if launch_expired() {
        None
    } else {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            _ = tokio::time::sleep_until(deadline) => None,
            guard = SPAWN_LOCK.lock() => Some(guard),
        }
    };
    if launch_expired() {
        output.cancelled = cancel.is_cancelled();
        output.timed_out = !output.cancelled;
        output.streams_complete = true;
        return Ok(output);
    }
    let mut child = command.spawn().map_err(io_error)?;
    #[cfg(target_os = "macos")]
    drop(spawn_guard);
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
    #[cfg(target_os = "macos")]
    if command.as_std().get_program() == "/usr/bin/sandbox-exec" {
        verify_seatbelt(cancel).await?;
    }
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

tokio::task_local! {
    static OBSERVED_RECEIPT: std::cell::RefCell<Option<ExecutionReceipt>>;
}

/// Collect launcher evidence for one invocation, including adapter errors and
/// cancellation, without sharing mutable state between concurrent requests.
pub async fn with_execution_receipt<F: std::future::Future>(
    action: F,
) -> (F::Output, Option<ExecutionReceipt>) {
    OBSERVED_RECEIPT
        .scope(Default::default(), async {
            let result = action.await;
            (result, OBSERVED_RECEIPT.with(std::cell::RefCell::take))
        })
        .await
}

pub(super) async fn run_tool(
    command: &mut Command,
    program: &Path,
    tool_id: &str,
    policy: ExecutionPolicy,
    cancel: &CancellationToken,
) -> Result<ProcessOutput, EngineError> {
    let start = Instant::now();
    validate_limits(policy.limits)?;
    #[cfg(target_os = "macos")]
    if !cancel.is_cancelled() && !policy.limits.timeout.is_zero() {
        verify_seatbelt(cancel).await?;
    }
    let output = capture(command, policy.limits, cancel).await?;
    let receipt = ExecutionReceipt {
        program: program.to_owned(),
        tool_id: tool_id.into(),
        platform: policy.platform,
        isolation_level: policy.isolation,
        isolation_verification: if output.spawned
            && policy.platform == Platform::Linux
            && policy.filesystem == FilesystemPolicy::HostPermissions
        {
            PolicyVerification::UnverifiedByHostOS
        } else if output.spawned
            && matches!(
                policy.isolation,
                PlatformIsolation::ProcessGroup | PlatformIsolation::SeatbeltAndProcessGroup
            )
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
    let _ = OBSERVED_RECEIPT.try_with(|slot| slot.replace(Some(receipt.clone())));
    Ok(ProcessOutput {
        receipt,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

fn validate_limits(limits: ResourceLimits) -> Result<(), EngineError> {
    if limits.max_stream_bytes > 8 << 20 || limits.timeout > Duration::from_secs(3600) {
        return Err(EngineError::new(
            "engineering_invalid_request",
            "Process limits exceed the host ceilings.",
        ));
    }
    Ok(())
}

/// Execute a trusted, absolute native program under the host policy.
pub async fn execute(
    tool_id: &str,
    program: &Path,
    args: &[&str],
    work: &Path,
    limits: ResourceLimits,
    cancel: &CancellationToken,
) -> Result<ProcessOutput, EngineError> {
    let policy = ExecutionPolicy::for_native_host(limits);
    execute_pinned(
        tool_id,
        program,
        args,
        work,
        &policy,
        &policy.hash(),
        cancel,
    )
    .await
}

/// Consume a previously reviewed native policy pin. Validate the actual host
/// rules as well as the digest before constructing or spawning a command.
pub async fn execute_pinned(
    tool_id: &str,
    program: &Path,
    args: &[&str],
    work: &Path,
    policy: &ExecutionPolicy,
    expected_hash: &str,
    cancel: &CancellationToken,
) -> Result<ProcessOutput, EngineError> {
    let platform = Platform::host();
    validate_limits(policy.limits)?;
    if policy != &ExecutionPolicy::for_native_host(policy.limits) || policy.hash() != expected_hash
    {
        return Err(EngineError::new(
            "engineering_policy_changed",
            "The approved process policy differs from the host policy.",
        ));
    }
    if !program.is_absolute() {
        return Err(EngineError::new(
            "engineering_invalid_request",
            "An absolute executable path is required.",
        ));
    }
    let work = work.canonicalize().map_err(io_error)?;
    if work.parent().is_none() || !work.is_dir() {
        return Err(EngineError::new(
            "engineering_invalid_request",
            "A staging directory is required.",
        ));
    }
    let mut child = match platform {
        Platform::MacOs => macos_command(program, &work)?,
        Platform::Linux if policy.filesystem == FilesystemPolicy::HostPermissions => {
            command(program, &work)
        }
        Platform::Linux => linux_command(program, &work)?,
        #[cfg(windows)]
        Platform::Windows => windows::launcher(program, &work)?,
        _ => {
            return Err(EngineError::new(
                "engineering_platform",
                "No native launcher for this platform.",
            ))
        }
    };
    child.args(args);
    run_tool(&mut child, program, tool_id, policy.clone(), cancel).await
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::{
        future::{poll_fn, Future},
        task::Poll,
    };

    #[tokio::test]
    async fn cancellation_and_timeout_while_waiting_to_spawn() {
        verify_seatbelt(&CancellationToken::new()).await.unwrap();
        let _spawn_guard = SPAWN_LOCK.lock().await;
        let work = tempfile::tempdir().unwrap();
        let program = Path::new("/usr/bin/touch");
        for (cancel_queued, timeout) in [
            (true, Duration::from_secs(3)),
            (false, Duration::from_millis(20)),
        ] {
            let cancel = CancellationToken::new();
            let mut command = macos_command(program, work.path()).unwrap();
            command.arg("unexpected");
            let policy = ExecutionPolicy::for_native_host(ResourceLimits {
                timeout,
                max_stream_bytes: 64,
            });
            let run = run_tool(&mut command, program, "queued", policy, &cancel);
            tokio::pin!(run);
            if cancel_queued {
                poll_fn(|cx| {
                    assert!(run.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                cancel.cancel();
            }
            let receipt = tokio::time::timeout(Duration::from_secs(1), run)
                .await
                .expect("queued launch did not return while the lock was held")
                .unwrap()
                .receipt;
            assert_eq!(receipt.cancelled, cancel_queued);
            assert_eq!(receipt.timed_out, !cancel_queued);
            assert!(receipt.streams_complete);
            assert_eq!(receipt.isolation_verification, PolicyVerification::Declared);
            assert!(!work.path().join("unexpected").exists());
        }
    }
}
