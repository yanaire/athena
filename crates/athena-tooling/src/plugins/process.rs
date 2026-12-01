use crate::{analysis::bounded_stream, cancelled, io_error, timeout};
use athena_core::EngineError;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

pub(super) struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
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

pub(super) fn macos_command(program: &Path, work: &Path) -> Result<Command, EngineError> {
    // Seatbelt's writable subpath must match the physical temporary directory.
    let work = work.canonicalize().map_err(io_error)?;
    let mut child = command(Path::new("/usr/bin/sandbox-exec"), &work);
    child
        .arg("-D")
        .arg(format!("WORK={}", work.display()))
        .args(["-p", "(version 1) (allow default) (deny network*) (deny file-write*) (allow file-write* (subpath (param \"WORK\")))"])
        .arg(program);
    Ok(child)
}

#[cfg(unix)]
struct ProcessGroup(Option<rustix::process::Pid>);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

pub(super) async fn run(
    command: &mut Command,
    deadline: Duration,
    stream_limit: usize,
    cancel: &CancellationToken,
) -> Result<Output, EngineError> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let mut child = command.spawn().map_err(io_error)?;
    #[cfg(unix)]
    let group = ProcessGroup(
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw),
    );
    let stdout = child.stdout.take().expect("configured stdout pipe");
    let stderr = child.stderr.take().expect("configured stderr pipe");
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        _ = tokio::time::sleep(deadline) => Err(timeout()),
        result = async {
            tokio::try_join!(
                bounded_stream(stdout, stream_limit),
                bounded_stream(stderr, stream_limit),
                async { child.wait().await.map_err(io_error) },
            )
        } => result,
    };
    #[cfg(unix)]
    drop(group);
    if result.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    let (stdout, stderr, status) = result?;
    Ok(Output {
        code: status.code().unwrap_or(-1),
        stdout,
        stderr,
    })
}
