//! The packaged helper is the only Windows launcher. The worker argument list
//! starts after '--' and the helper's own working directory is its install dir.
use super::*;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;

fn unavailable() -> EngineError {
    EngineError::new(
        "engineering_platform",
        "A packaged restricted-token, AppContainer and kill-on-close job launcher is required.",
    )
}

fn helper() -> Result<PathBuf, EngineError> {
    let path = std::env::current_exe()
        .map_err(|_| unavailable())?
        .with_file_name("windows-engineering-sandbox.exe");
    let metadata = path.symlink_metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
        return Err(unavailable());
    }
    Ok(path)
}

pub(super) fn launcher(program: &Path, work: &Path) -> Result<Command, EngineError> {
    let path = helper()?;
    if !program.is_file() || !work.is_dir() || work.parent().is_none() {
        return Err(unavailable());
    }
    let mut child = command(&path, path.parent().ok_or_else(unavailable)?);
    child.env_clear();
    if let Some(root) = std::env::var_os("SystemRoot") {
        child.env("SystemRoot", root);
    }
    child.args(["run-v1"]).arg(work).arg(program).arg("--");
    Ok(child)
}

pub(super) fn require_helper_command(command: &Command) -> Result<(), EngineError> {
    if command.as_std().get_program() != helper()?.as_os_str() {
        return Err(unavailable());
    }
    Ok(())
}
