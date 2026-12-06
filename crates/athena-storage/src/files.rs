use super::{busy, invalid_store, sql_error, Result};
use athena_core::EngineError;
use rusqlite::{Connection, OpenFlags};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

fn path_error() -> EngineError {
    EngineError::new(
        "storage_path",
        "Expected an accessible native database in a private local directory.",
    )
}

pub(super) fn prepare_database(
    path: &Path,
    create: bool,
    windows_acl_helper: Option<&Path>,
) -> Result<PathBuf> {
    let path = std::path::absolute(path).map_err(|_| path_error())?;
    let parent = path.parent().ok_or_else(path_error)?;
    let name = path.file_name().ok_or_else(path_error)?;
    let parent = private_directory(parent, create, windows_acl_helper)?;
    let path = parent.join(name);
    match fs::symlink_metadata(&path) {
        Ok(_) => (),
        Err(e) if e.kind() == ErrorKind::NotFound && create => {
            initialize(&path, &parent, windows_acl_helper)?;
        }
        Err(_) => return Err(path_error()),
    }
    validate_file(&path, windows_acl_helper)?;

    // Identify even foreign WAL databases without opening them in SQLite or creating
    // their shared-memory files. The transaction header is checked again by SQLite.
    let mut header = [0u8; 72];
    File::open(&path)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|_| invalid_store())?;
    if &header[..16] != b"SQLite format 3\0" || &header[68..72] != b"ATHA" {
        return Err(invalid_store());
    }
    Ok(path)
}

pub(super) fn private_directory(
    path: &Path,
    create: bool,
    windows_acl_helper: Option<&Path>,
) -> Result<PathBuf> {
    #[cfg(unix)]
    if let Some(ancestor) = path.parent() {
        validate_ancestry(ancestor)?;
    }
    if create && !path.exists() {
        create_private_dir(path, windows_acl_helper)?;
    }
    validate_directory(path, windows_acl_helper)?;
    path.canonicalize().map_err(|_| path_error())
}

pub(super) fn protect_temporary(path: &Path, windows_acl_helper: Option<&Path>) -> Result<()> {
    #[cfg(windows)]
    windows_acl(path, "protect", windows_acl_helper)?;
    validate_file(path, windows_acl_helper)
}

const PROVIDER_KEY_PREFIX: &str = "key-";
const PROVIDER_KEY_RANDOM_LEN: usize = 24;
pub(super) const MAX_PROVIDER_KEY_BYTES: usize = 8192;

fn provider_key_error() -> EngineError {
    EngineError::new(
        "provider_credential_unavailable",
        "The private provider credential storage is unavailable.",
    )
}

pub(super) fn provider_key_directory(
    database: &Path,
    create: bool,
    windows_acl_helper: Option<&Path>,
) -> Result<PathBuf> {
    let dir = private_directory(
        &database.with_added_extension("provider-credentials"),
        create,
        windows_acl_helper,
    )
    .map_err(|_| provider_key_error())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if dir
            .metadata()
            .map_err(|_| provider_key_error())?
            .permissions()
            .mode()
            & 0o077
            != 0
        {
            return Err(provider_key_error());
        }
    }
    Ok(dir)
}

pub(super) fn is_provider_key_file(name: &str) -> bool {
    name.strip_prefix(PROVIDER_KEY_PREFIX)
        .is_some_and(|suffix| {
            suffix.len() == PROVIDER_KEY_RANDOM_LEN
                && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

pub(super) fn stage_provider_key(
    directory: &Path,
    key: &str,
    windows_acl_helper: Option<&Path>,
) -> Result<tempfile::NamedTempFile> {
    let mut candidate = tempfile::Builder::new()
        .prefix(PROVIDER_KEY_PREFIX)
        .rand_bytes(PROVIDER_KEY_RANDOM_LEN)
        .tempfile_in(directory)
        .map_err(|_| provider_key_error())?;
    protect_temporary(candidate.path(), windows_acl_helper).map_err(|_| provider_key_error())?;
    candidate
        .write_all(key.as_bytes())
        .and_then(|()| candidate.as_file().sync_all())
        .map_err(|_| provider_key_error())?;
    #[cfg(unix)]
    {
        // The parent and entry must be durable before SQLite publishes the file name.
        let parent = directory.parent().ok_or_else(provider_key_error)?;
        for dir in [directory, parent] {
            File::open(dir)
                .and_then(|f| f.sync_all())
                .map_err(|_| provider_key_error())?;
        }
    }
    Ok(candidate)
}

pub(super) fn valid_provider_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_PROVIDER_KEY_BYTES
        && key.bytes().all(|b| b.is_ascii_graphic())
}

pub(super) fn read_provider_key(
    directory: &Path,
    name: &str,
    windows_acl_helper: Option<&Path>,
) -> Result<String> {
    if !is_provider_key_file(name) {
        return Err(provider_key_error());
    }
    let path = directory.join(name);
    validate_file(&path, windows_acl_helper).map_err(|_| provider_key_error())?;
    let mut key = String::new();
    File::open(path)
        .and_then(|file| {
            file.take((MAX_PROVIDER_KEY_BYTES + 1) as u64)
                .read_to_string(&mut key)
        })
        .map_err(|_| provider_key_error())?;
    if !valid_provider_key(&key) {
        return Err(provider_key_error());
    }
    Ok(key)
}

pub(super) fn initialize(
    path: &Path,
    parent: &Path,
    _windows_acl_helper: Option<&Path>,
) -> Result<()> {
    // Publish the complete schema in one no-clobber operation. Empty, foreign and
    // newer databases are never adopted. A racing opener sees a complete store.
    let candidate = tempfile::NamedTempFile::new_in(parent).map_err(|_| path_error())?;
    protect_temporary(candidate.path(), _windows_acl_helper)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let mut db = Connection::open_with_flags(candidate.path(), flags).map_err(sql_error)?;
    let tx = db.transaction().map_err(sql_error)?;
    tx.execute_batch(include_str!("schema.sql"))
        .map_err(sql_error)?;
    tx.commit().map_err(sql_error)?;
    db.close().map_err(|(_, e)| sql_error(e))?;
    match candidate.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(path_error()),
    }
}

pub(super) struct Lease(File);

impl Drop for Lease {
    fn drop(&mut self) {
        // Unlock explicitly because a forked child may still hold the same descriptor.
        let _ = self.0.unlock();
    }
}

pub(super) fn lease(
    path: &Path,
    session_key: i64,
    windows_acl_helper: Option<&Path>,
) -> Result<Lease> {
    // A database-assigned integer keeps user-controlled identifiers out of paths.
    // Do not remove lease files on release: unlinking a locked inode can split owners.
    let lock_path = path.with_added_extension(format!("lease-{session_key}"));
    ensure_lock_file(&lock_path, windows_acl_helper)?;
    validate_file(&lock_path, windows_acl_helper)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|_| path_error())?;
    if lock.metadata().map_err(|_| path_error())?.len() != 0 {
        return Err(path_error());
    }
    match lock.try_lock() {
        Ok(()) => Ok(Lease(lock)),
        Err(TryLockError::WouldBlock) => Err(busy()),
        Err(TryLockError::Error(_)) => Err(path_error()),
    }
}

#[cfg(all(test, unix))]
mod lease_tests {
    use super::*;

    #[test]
    fn dropping_owner_unlocks_even_if_descriptor_is_duplicated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.sqlite");
        let owner = lease(&path, 1, None).unwrap();
        let inherited = owner.0.try_clone().unwrap();
        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path.with_added_extension("lease-1"))
            .unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        drop(owner);
        contender.try_lock().unwrap();
        drop(inherited);
    }
}

#[cfg(unix)]
fn create_private_dir(path: &Path, _: Option<&Path>) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    existing_ok(fs::DirBuilder::new().mode(0o700).create(path))
}

#[cfg(unix)]
fn ensure_lock_file(path: &Path, _: Option<&Path>) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    existing_ok(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map(drop),
    )
}

#[cfg(unix)]
fn existing_ok(result: std::io::Result<()>) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(path_error()),
    }
}

// A private leaf can still be renamed by another user if an ancestor grants
// directory write access. Shared sticky temp directories preserve child ownership.
#[cfg(unix)]
fn validate_ancestry(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let uid = rustix::process::geteuid().as_raw();
    // In a user namespace the host root can be exposed as an unmapped uid.
    let root_owner = fs::metadata("/").map_err(|_| path_error())?.uid();
    let canonical = path.canonicalize().map_err(|_| path_error())?;
    for dir in path.ancestors().chain(canonical.ancestors()) {
        let info = fs::symlink_metadata(dir).map_err(|_| path_error())?;
        let trusted_owner = [0, uid, root_owner].contains(&info.uid());
        let protected = info.is_dir() && (info.mode() & 0o022 == 0 || info.mode() & 0o1000 != 0);
        if !(trusted_owner && (protected || info.is_symlink())) {
            return Err(path_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn validate_directory(path: &Path, _: Option<&Path>) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let info = fs::symlink_metadata(path).map_err(|_| path_error())?;
    if info.is_dir()
        && info.uid() == rustix::process::geteuid().as_raw()
        && info.mode() & 0o022 == 0
    {
        Ok(())
    } else {
        Err(path_error())
    }
}

#[cfg(unix)]
pub(super) fn validate_file(path: &Path, _: Option<&Path>) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let info = fs::symlink_metadata(path).map_err(|_| path_error())?;
    if info.is_file()
        && info.nlink() == 1
        && info.uid() == rustix::process::geteuid().as_raw()
        && info.mode() & 0o077 == 0
    {
        Ok(())
    } else {
        Err(path_error())
    }
}

#[cfg(windows)]
fn windows_acl(path: &Path, operation: &str, installed_helper: Option<&Path>) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let helper = match installed_helper {
        Some(path) => path.to_path_buf(),
        None => std::env::current_exe()
            .map_err(|_| path_error())?
            .with_file_name("windows-private-storage.exe"),
    };
    let dir = helper.parent().ok_or_else(path_error)?;
    for asset in [&helper, &helper.with_added_extension("config")] {
        if !fs::symlink_metadata(asset).is_ok_and(|info| info.is_file()) {
            return Err(EngineError::new(
                "storage_acl_unavailable",
                "The Windows private storage helper must be installed beside the native binary.",
            ));
        }
    }
    let mut command = Command::new(&helper);
    command.arg(operation).current_dir(dir).env_clear();
    for name in [
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| path_error())?;
    let input = child
        .stdin
        .take()
        .ok_or_else(path_error)?
        .write_all(path.to_str().ok_or_else(path_error)?.as_bytes());
    let answer = child.wait_with_output().map_err(|_| path_error())?;
    if input.is_ok() && answer.status.success() && answer.stdout == b"ATHENA_PRIVATE_STORAGE_OK" {
        Ok(())
    } else {
        Err(path_error())
    }
}

#[cfg(windows)]
fn create_private_dir(path: &Path, helper: Option<&Path>) -> Result<()> {
    windows_acl(path, "create-directory", helper)
}

#[cfg(windows)]
fn ensure_lock_file(path: &Path, helper: Option<&Path>) -> Result<()> {
    windows_acl(path, "create-lock", helper)
}

#[cfg(windows)]
fn validate_directory(path: &Path, helper: Option<&Path>) -> Result<()> {
    if !fs::symlink_metadata(path).is_ok_and(|info| info.is_dir()) {
        return Err(path_error());
    }
    windows_acl(path, "check", helper)
}

#[cfg(windows)]
pub(super) fn validate_file(path: &Path, helper: Option<&Path>) -> Result<()> {
    if !fs::symlink_metadata(path).is_ok_and(|info| info.is_file()) {
        return Err(path_error());
    }
    windows_acl(path, "check", helper)?;
    let file = File::open(path).map_err(|_| path_error())?;
    let info = winapi_util::file::information(&file).map_err(|_| path_error())?;
    if info.number_of_links() != 1 {
        return Err(path_error());
    }
    Ok(())
}
