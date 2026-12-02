use super::{path_error, Result};
use crate::migration::{self, SourceGuard};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use url::Url;

pub(super) struct Root {
    pub path: PathBuf,
    original: PathBuf,
    #[cfg(unix)]
    dir: File,
    #[cfg(windows)]
    _ancestry: Vec<File>,
}

impl Root {
    pub fn open(path: &Path) -> Result<Option<Self>> {
        let original = std::path::absolute(path).map_err(|_| path_error())?;
        let listed = match fs::symlink_metadata(&original) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Ok(info) if ordinary(&info, true) => info,
            _ => return Err(path_error()),
        };
        #[cfg(windows)]
        let original_pin = open_entry(&original, true).map_err(|_| path_error())?;
        let path = original.canonicalize().map_err(|_| path_error())?;
        #[cfg(unix)]
        let dir = {
            use rustix::fs::{open, openat, Mode, OFlags};
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut dir = open("/", flags, Mode::empty()).map_err(|_| path_error())?;
            for part in path.components().skip(1) {
                dir = openat(&dir, part.as_os_str(), flags, Mode::empty())
                    .map_err(|_| path_error())?;
            }
            let dir = File::from(dir);
            if !same_inode(&listed, &dir.metadata().map_err(|_| path_error())?) {
                return Err(path_error());
            }
            dir
        };
        #[cfg(windows)]
        let _ancestry = pin_dirs(&path).map_err(|_| path_error())?;
        #[cfg(windows)]
        if _ancestry
            .last()
            .map(identity)
            .transpose()
            .map_err(|_| path_error())?
            != Some(identity(&original_pin).map_err(|_| path_error())?)
        {
            return Err(path_error());
        }
        #[cfg(windows)]
        let _ = listed;
        Ok(Some(Self {
            path,
            original,
            #[cfg(unix)]
            dir,
            #[cfg(windows)]
            _ancestry,
        }))
    }

    // The former host wrote absolute paths. They are accepted only when they
    // resolve lexically under this selected workspace and pass the same confined walk.
    pub fn relative(&self, value: &str, roots: &[&str]) -> Option<PathBuf> {
        if value.len() > 4096 || value.chars().any(char::is_control) {
            return None;
        }
        let value = Path::new(value);
        let relative = if value.is_absolute() {
            value
                .strip_prefix(&self.path)
                .or_else(|_| value.strip_prefix(&self.original))
                .ok()?
        } else {
            value
        };
        let mut parts = relative.components();
        let first = parts.next()?.as_os_str().to_str()?;
        if !roots.contains(&first) {
            return None;
        }
        let safe = parts.all(|part| {
            let Component::Normal(part) = part else {
                return false;
            };
            let Some(part) = part.to_str() else {
                return false;
            };
            let lower = part.to_ascii_lowercase();
            !part.contains(['\\', ':'])
                && !part.ends_with([' ', '.'])
                && !matches!(
                    lower.as_str(),
                    "auth" | "auth.json" | ".agent" | ".env" | "keychain" | ".ssh"
                )
                && !lower.contains("credential")
                && !lower.contains("secret")
                && ![".sqlite", ".sqlite3", ".db", ".db3", ".key", ".pem"]
                    .iter()
                    .any(|suffix| lower.ends_with(suffix))
        });
        safe.then(|| relative.to_path_buf())
    }

    pub fn session_paths(&self) -> Result<Vec<PathBuf>> {
        let mut pending = vec![(PathBuf::from("sessions"), 0usize)];
        let mut paths = Vec::new();
        let mut visited = 0usize;
        while let Some((directory, depth)) = pending.pop() {
            let entries = match self.entries(&directory) {
                Ok(entries) => entries,
                Err(error) if error.kind() == ErrorKind::FileTooLarge => return Err(super::limit()),
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::InvalidInput) =>
                {
                    continue
                }
                Err(_) => return Err(path_error()),
            };
            visited += entries.len();
            if visited > super::MAX_ROWS {
                return Err(super::limit());
            }
            for (name, is_dir) in entries {
                let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else {
                    continue;
                };
                let path = directory.join(name);
                if is_dir && depth < 4 {
                    pending.push((path, depth + 1));
                } else if !is_dir && path.extension().is_some_and(|suffix| suffix == "jsonl") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        Ok(paths)
    }

    #[cfg(unix)]
    fn entries(&self, relative: &Path) -> io::Result<Vec<(std::ffi::OsString, bool)>> {
        use rustix::fs::{openat, statat, AtFlags, Dir, FileType, Mode, OFlags};
        use std::os::unix::ffi::OsStrExt;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let mut dir = self.dir.try_clone()?;
        for component in relative.components() {
            match openat(&dir, component.as_os_str(), flags, Mode::empty()) {
                Ok(next) => dir = next.into(),
                Err(error)
                    if error == rustix::io::Errno::LOOP || error == rustix::io::Errno::NOTDIR =>
                {
                    return Err(io::Error::from(ErrorKind::InvalidInput));
                }
                Err(error) => return Err(error.into()),
            }
        }
        let mut entries = Vec::new();
        let mut listing = Dir::read_from(&dir)?;
        let mut seen = 0usize;
        while let Some(entry) = listing.read() {
            seen += 1;
            if seen > super::MAX_ROWS {
                return Err(io::Error::from(ErrorKind::FileTooLarge));
            }
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let kind = if entry.file_type() == FileType::Unknown {
                let stat = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
                FileType::from_raw_mode(stat.st_mode)
            } else {
                entry.file_type()
            };
            if matches!(kind, FileType::Directory | FileType::RegularFile) {
                entries.push((
                    std::ffi::OsStr::from_bytes(name.to_bytes()).to_owned(),
                    kind == FileType::Directory,
                ));
            }
        }
        Ok(entries)
    }

    #[cfg(windows)]
    fn entries(&self, relative: &Path) -> io::Result<Vec<(std::ffi::OsString, bool)>> {
        let mut directory = self.path.clone();
        let mut pins = Vec::new();
        for component in relative.components() {
            directory.push(component.as_os_str());
            pins.push(open_entry(&directory, true)?);
        }
        let mut entries = Vec::new();
        for (index, entry) in fs::read_dir(directory)?.enumerate() {
            if index >= super::MAX_ROWS {
                return Err(io::Error::from(ErrorKind::FileTooLarge));
            }
            let entry = entry?;
            let info = fs::symlink_metadata(entry.path())?;
            if ordinary(&info, true) || ordinary(&info, false) {
                entries.push((entry.file_name(), info.is_dir()));
            }
        }
        Ok(entries)
    }

    pub fn file(&self, relative: &Path) -> io::Result<File> {
        let mut parts = relative.components().peekable();
        if !parts
            .clone()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        }
        #[cfg(unix)]
        let file = {
            use rustix::fs::{openat, Mode, OFlags};
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let mut dir = self.dir.try_clone()?;
            let leaf = loop {
                let part = parts.next().ok_or(ErrorKind::InvalidInput)?;
                if parts.peek().is_none() {
                    break part;
                }
                dir = openat(
                    &dir,
                    part.as_os_str(),
                    flags | OFlags::DIRECTORY,
                    Mode::empty(),
                )?
                .into();
            };
            File::from(openat(&dir, leaf.as_os_str(), flags, Mode::empty())?)
        };
        #[cfg(windows)]
        let file = {
            let mut pins = Vec::new();
            let mut path = self.path.clone();
            loop {
                path.push(parts.next().ok_or(ErrorKind::InvalidInput)?.as_os_str());
                let is_dir = parts.peek().is_some();
                let handle = open_entry(&path, is_dir)?;
                if !is_dir {
                    break handle;
                }
                pins.push(handle);
            }
        };
        let meta = file.metadata()?;
        if !ordinary(&meta, false) || link_count(&file, &meta)? != 1 {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        }
        Ok(file)
    }
}

#[cfg(unix)]
fn same_inode(left: &Metadata, right: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev() && left.ino() == right.ino()
}

pub(super) fn ordinary(meta: &Metadata, dir: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    if dir {
        meta.is_dir()
    } else {
        meta.is_file()
    }
}

#[cfg(windows)]
fn open_entry(path: &Path, is_dir: bool) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    const NO_REPARSE: u32 = 0x00200000;
    const BACKUP_SEMANTICS: u32 = 0x02000000;
    let file = File::options()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .custom_flags(NO_REPARSE | BACKUP_SEMANTICS)
        .open(path)?;
    if !ordinary(&file.metadata()?, is_dir) {
        return Err(io::Error::from(ErrorKind::InvalidInput));
    }
    Ok(file)
}

#[cfg(windows)]
fn pin_dirs(path: &Path) -> io::Result<Vec<File>> {
    let paths: Vec<_> = path.ancestors().collect();
    paths
        .into_iter()
        .rev()
        .map(|path| open_entry(path, true))
        .collect()
}

fn link_count(_file: &File, _meta: &Metadata) -> io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(_meta.nlink())
    }
    #[cfg(windows)]
    {
        Ok(winapi_util::file::information(_file)?.number_of_links())
    }
}

fn identity(_file: &File) -> io::Result<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = _file.metadata()?;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(_file)?;
        Ok((info.volume_serial_number(), info.file_index()))
    }
}

pub(super) fn bounded_file(file: File, size_limit: usize) -> io::Result<Vec<u8>> {
    let metadata = file.metadata()?;
    let size = usize::try_from(metadata.len()).map_err(|_| ErrorKind::InvalidData)?;
    if size > size_limit {
        return Err(io::Error::from(ErrorKind::InvalidData));
    }
    let mut bytes = Vec::with_capacity(size);
    (&file).take(size as u64 + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() != size
        || after.len() != metadata.len()
        || after.modified()? != metadata.modified()?
    {
        return Err(io::Error::from(ErrorKind::InvalidData));
    }
    Ok(bytes)
}

fn companion_file(root: &Root, name: &str, suffix: &str) -> Result<Option<File>> {
    let relative = format!("{name}{suffix}");
    match root.file(Path::new(&relative)) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(path_error()),
    }
}

// Use the existing read-only WAL policy. A cold database opens immutable, with raw
// bytes checked around the transaction because immutable mode takes no SQLite lock.
pub(super) fn database<T>(
    root: &Root,
    name: &str,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<Option<T>> {
    #[cfg(unix)]
    let check_root = || {
        let held = root.dir.metadata().map_err(|_| path_error())?;
        let named = fs::symlink_metadata(&root.path).map_err(|_| path_error())?;
        if !ordinary(&named, true) || !same_inode(&held, &named) {
            return Err(migration::source_busy());
        }
        Ok(())
    };
    #[cfg(unix)]
    check_root()?;
    let Some(database) = companion_file(root, name, "")? else {
        return Ok(None);
    };
    let path = root.path.join(name);
    let identity_at = |file: &File| identity(file).map_err(|_| path_error());
    let db_identity = identity_at(&database)?;
    let guard = SourceGuard::open(&path)?;
    if identity_at(&guard.file)? != db_identity {
        return Err(migration::source_busy());
    }
    let wal = companion_file(root, name, "-wal")?;
    let shm = companion_file(root, name, "-shm")?;
    if guard.has_live_wal != wal.is_some() || wal.is_some() != shm.is_some() {
        return Err(migration::source_busy());
    }
    let cold = if wal.is_none() {
        Some(migration::digest(&database)?)
    } else {
        None
    };
    let mut uri = Url::from_file_path(path).map_err(|_| path_error())?;
    uri.set_query(Some(if cold.is_some() {
        "mode=ro&immutable=1"
    } else {
        "mode=ro&readonly_shm=1"
    }));
    let mut db = Connection::open_with_flags(
        uri.as_str(),
        migration::read_flags() | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(migration::sql_error)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(migration::sql_error)?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(migration::sql_error)?;
    let tx = db.transaction().map_err(migration::sql_error)?;
    let value = read(&tx)?;
    #[cfg(unix)]
    check_root()?;
    for (suffix, original) in [
        ("", Some(&database)),
        ("-wal", wal.as_ref()),
        ("-shm", shm.as_ref()),
        ("-journal", None),
    ] {
        let current = companion_file(root, name, suffix)?;
        if current.as_ref().map(identity_at).transpose()?
            != original.map(identity_at).transpose()?
        {
            return Err(migration::source_busy());
        }
    }
    if let Some(before) = cold {
        let mut current = root.file(Path::new(name)).map_err(|_| path_error())?;
        if db_identity != identity_at(&current)? || before != migration::digest(&mut current)? {
            return Err(migration::source_busy());
        }
    }
    tx.commit().map_err(migration::sql_error)?;
    Ok(Some(value))
}
