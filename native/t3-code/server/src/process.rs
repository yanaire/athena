//! Short-lived helper processes used by Git, provider discovery and local
//! tools. Never echo stderr or arguments that may include account information.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;

pub fn isolate(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.env_remove("T3CODE_DEV_AUTH_TOKEN")
        .env_remove("T3CODE_MCP_TOKEN")
        .env_remove("ELECTRON_RUN_AS_NODE");
}

pub fn end(child: &mut Child) {
    #[cfg(unix)]
    {
        use nix::{
            sys::signal::{Signal, killpg},
            unistd::Pid,
        };
        // Child was created with process_group(0) by this host.
        if let Ok(pid) = i32::try_from(child.id()) {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn output(
    cmd: &mut Command,
    source: &[u8],
    success: &[i32],
    seconds: u64,
    limit: usize,
    what: &str,
) -> Result<Vec<u8>> {
    controlled(cmd, source, success, seconds, limit, what, None)
}

pub fn controlled(
    cmd: &mut Command,
    source: &[u8],
    success: &[i32],
    seconds: u64,
    limit: usize,
    what: &str,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<Vec<u8>> {
    isolate(cmd);
    cmd.stdin(if source.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    // Only isolated Git fixtures may print Git stderr. Production callers
    // must not expose child output, which can include sensitive arguments.
    #[cfg(test)]
    if what.starts_with("Git ")
        && matches!(
            thread::current().name(),
            Some("peer::git::tests::move_preserves_staging_and_primary_checkouts")
                | Some(
                    "workspace::task_folder::tests::repository_selection_layout_approval_and_rollback"
                )
        )
    {
        cmd.stderr(Stdio::inherit());
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("Cannot start {what}"))?;
    let mut stdout = child.stdout.take().context("Child has no stdout")?;
    thread::scope(|scope| -> Result<Vec<u8>> {
        let writer = child
            .stdin
            .take()
            .map(|mut pipe| scope.spawn(move || pipe.write_all(source)));
        let reader = scope.spawn(move || -> std::io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            (&mut stdout)
                .take((limit + 1) as u64)
                .read_to_end(&mut bytes)?;
            drop(stdout);
            Ok(bytes)
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
        let status = loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if cancel.is_some_and(|c| c.is_cancelled()) {
                end(&mut child);
                bail!("{what} cancelled");
            }
            if left.is_zero() {
                end(&mut child);
                bail!("{what} timed out after {seconds}s");
            }
            let duration = if cancel.is_some() {
                left.min(Duration::from_millis(200))
            } else {
                left
            };
            match child.wait_timeout(duration) {
                Ok(Some(status)) => break status,
                Ok(None) => continue,
                Err(e) => {
                    end(&mut child);
                    return Err(e.into());
                }
            }
        };
        let bytes = reader
            .join()
            .map_err(|_| anyhow::anyhow!("Output reader failed"))??;
        ensure!(bytes.len() <= limit, "Output from {what} was too large");
        ensure!(
            status.code().is_some_and(|code| success.contains(&code)),
            "{what} failed ({status})"
        );
        if let Some(writer) = writer {
            writer
                .join()
                .map_err(|_| anyhow::anyhow!("Input writer failed"))??;
        }
        Ok(bytes)
    })
}
