//! Publish bounded, owner-readable dataset copies in a notebook's private input directory.

pub const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
#[cfg(unix)]
const STAGE: &str = ".dataset-stage.tmp";

#[cfg(unix)]
impl crate::DesktopStore {
    pub fn write_notebook_input(
        &self,
        project: &str,
        notebook: &str,
        file_name: &str,
        bytes: &[u8],
    ) -> crate::Result<()> {
        use athena_core::EngineError;

        let valid = |name: &str, extras: &[u8], max: usize| {
            !name.is_empty()
                && name.len() <= max
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || extras.contains(&b))
        };
        if !valid(notebook, b"-_", 64)
            || !file_name.starts_with("dataset-")
            || !valid(file_name, b"-_.", 180)
            || bytes.len() as u64 > MAX_INPUT_BYTES
        {
            return Err(EngineError::new(
                "invalid_notebook_input",
                "Invalid notebook input name or size.",
            ));
        }
        let root = self.v040_project_dir(project, "notebooks")?;
        let notebooks = crate::research_bundle::directory_handle(&root).map_err(input_error)?;
        let work = private_child(&notebooks, &format!("work-{notebook}")).map_err(input_error)?;
        let inputs = private_child(&work, "inputs").map_err(input_error)?;
        write_input(&inputs, file_name, bytes).map_err(input_error)?;
        work.sync_all()
            .and_then(|()| notebooks.sync_all())
            .map_err(input_error)?;
        Ok(())
    }
}

#[cfg(unix)]
fn input_error(error: std::io::Error) -> athena_core::EngineError {
    use std::io::ErrorKind;
    let (code, message) = match error.kind() {
        ErrorKind::AlreadyExists => (
            "notebook_input_exists",
            "This dataset edition is already present in the notebook.",
        ),
        ErrorKind::FileTooLarge => (
            "notebook_input_quota",
            "Notebook inputs are limited to 16 editions and 32 MiB total.",
        ),
        _ => (
            "notebook_input_storage",
            "Cannot safely write a private notebook input.",
        ),
    };
    athena_core::EngineError::new(code, message)
}

#[cfg(unix)]
fn private_child(parent: &std::fs::File, name: &str) -> std::io::Result<std::fs::File> {
    use rustix::{
        fs::{mkdirat, openat, Mode, OFlags},
        io::Errno,
    };
    use std::os::unix::fs::MetadataExt;
    match mkdirat(parent, name, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => (),
        Err(err) => return Err(err.into()),
    }
    let dir: std::fs::File = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into();
    let metadata = dir.metadata()?;
    if metadata.mode() & 0o077 != 0 || metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}

#[cfg(unix)]
fn write_input(dir: &std::fs::File, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    use rustix::fs::{fchmod, openat, statat, unlinkat, AtFlags, Dir, FileType, Mode, OFlags};
    use std::{
        io::{ErrorKind, Write},
        os::unix::fs::MetadataExt,
    };

    let mut count = 0;
    let mut total = bytes.len() as u64;
    for (index, entry) in Dir::read_from(dir)?.enumerate() {
        if index >= 32 {
            return Err(ErrorKind::FileTooLarge.into());
        }
        let entry = entry?;
        let leaf = entry.file_name();
        if matches!(leaf.to_bytes(), b"." | b"..") {
            continue;
        }
        if leaf.to_bytes() == name.as_bytes() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        let stat = statat(dir, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(ErrorKind::InvalidData.into());
        }
        if leaf.to_bytes() == STAGE.as_bytes() {
            // The desktop lease serializes publishers and the private namespace reserves stage names.
            unlinkat(dir, leaf, AtFlags::empty())?;
            continue;
        }
        count += 1;
        total = total.saturating_add(stat.st_size as u64);
        if count >= 16 || total > 2 * MAX_INPUT_BYTES {
            return Err(ErrorKind::FileTooLarge.into());
        }
    }
    let mut file: std::fs::File = openat(
        dir,
        STAGE,
        OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::WRONLY,
        Mode::RUSR | Mode::WUSR,
    )?
    .into();
    let published: std::io::Result<()> = (|| {
        file.write_all(bytes)?;
        fchmod(&file, Mode::RUSR)?;
        file.sync_all()?;
        let stat = statat(dir, STAGE, AtFlags::SYMLINK_NOFOLLOW)?;
        let metadata = file.metadata()?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_ino != metadata.ino()
        {
            return Err(ErrorKind::InvalidData.into());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        rustix::fs::renameat_with(dir, STAGE, dir, name, rustix::fs::RenameFlags::NOREPLACE)?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            rustix::fs::linkat(dir, STAGE, dir, name, AtFlags::empty())?;
            unlinkat(dir, STAGE, AtFlags::empty())?;
        }
        Ok(())
    })();
    if published.is_err() {
        let _ = unlinkat(dir, STAGE, AtFlags::empty());
    }
    published?;
    dir.sync_all()
}
