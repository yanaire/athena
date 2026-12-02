//! Read-only capture and verification of the legacy workspace SQLite database.

pub mod artifact;
pub(crate) mod pi_archive;
pub mod pi_tree;
mod workspace;

pub use pi_archive::{PiArchiveReceipt, PiBranchEligibility, PiContinuationReceipt};
pub use workspace::*;

use crate::{files, Result};
use athena_core::EngineError;
use rusqlite::{
    backup::{Backup, StepResult},
    Connection, OpenFlags,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use url::Url;

const FORMAT: &str = "athena-legacy-workspace-snapshot";
const PROJECT_KIND_INDEX: (&str, &str) = ("index", "records_project_kind");
const REQUIRED_OBJECTS: &[(&str, &str)] = &[
    ("index", "records_scope"),
    ("table", "metadata"),
    ("table", "projects"),
    ("table", "receipts"),
    ("table", "records"),
    ("table", "sessions"),
];
const TABLES: &[&str] = &["metadata", "projects", "receipts", "records", "sessions"];

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Schema {
    application_id: i64,
    user_version: i64,
    schema_sha256: String,
    counts: BTreeMap<&'static str, i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    format: &'static str,
    version: u8,
    sha256: String,
    bytes: u64,
    #[serde(flatten)]
    schema: Schema,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    snapshot: Receipt,
    artifact_records: i64,
    other_records: i64,
}

/// Capture one consistent, committed snapshot into a fresh private destination.
pub fn snapshot(source: &Path, destination: &Path) -> Result<Receipt> {
    snapshot_with_acl(source, destination, None)
}

fn snapshot_with_acl(
    source: &Path,
    destination: &Path,
    windows_acl_helper: Option<&Path>,
) -> Result<Receipt> {
    let source = sqlite_file(source)?;
    let destination = std::path::absolute(destination).map_err(|_| path_error())?;
    let name = destination.file_name().ok_or_else(path_error)?;
    let parent = files::private_directory(
        destination.parent().ok_or_else(path_error)?,
        false,
        windows_acl_helper,
    )?;
    let destination = parent.join(name);
    if exists(&destination)? {
        return Err(destination_exists());
    }
    check_sidecars(&destination, false)?;
    if ["-wal", "-shm", "-journal"]
        .into_iter()
        .any(|suffix| companion(&source, suffix) == destination)
    {
        return Err(path_error());
    }

    let source_guard = SourceGuard::open(&source)?;
    let cold = if source_guard.has_live_wal {
        None
    } else {
        Some(source_guard.stabilize_closed(&source, &parent, windows_acl_helper)?)
    };
    let (source_path, uri_query) = match &cold {
        Some(copy) => (copy.path(), "mode=ro&immutable=1"),
        None => (source.as_path(), "mode=ro&readonly_shm=1"),
    };
    let mut source_uri = Url::from_file_path(source_path).map_err(|_| path_error())?;
    source_uri.set_query(Some(uri_query));
    let mut db = Connection::open_with_flags(
        source_uri.as_str(),
        read_flags() | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(sql_error)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(sql_error)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(sql_error)?;
    // Pin the source transaction before computing the expected copy signature.
    let source_tx = db.transaction().map_err(sql_error)?;
    let source_schema = inspect(&source_tx)?;

    let copy = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
    files::protect_temporary(copy.path(), windows_acl_helper)?;
    let mut output = Connection::open_with_flags(
        copy.path(),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(sql_error)?;
    copy_database(&source_tx, &mut output)?;
    source_tx.commit().map_err(sql_error)?;
    let mode: String = output
        .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
        .map_err(sql_error)?;
    if mode != "delete" {
        return Err(invalid_snapshot());
    }
    output.close().map_err(|(_, error)| sql_error(error))?;
    copy.as_file().sync_all().map_err(io_error)?;

    let receipt = inspect_snapshot(copy.path())?;
    if receipt.schema != source_schema {
        return Err(invalid_snapshot());
    }
    copy.persist_noclobber(&destination).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            destination_exists()
        } else {
            io_error(error.error)
        }
    })?;
    Ok(receipt)
}

struct SourceGuard {
    file: File,
    has_live_wal: bool,
    #[cfg(windows)]
    _wal: Option<File>,
}

impl SourceGuard {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(io_error)?;
        #[cfg(unix)]
        // Match SQLite's advisory read lock so the last live writer cannot
        // remove WAL files between inspection and opening the read transaction.
        rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockShared)
            .map_err(|_| source_busy())?;
        check_sidecars(path, true)?;
        let wal_path = companion(path, "-wal");
        let has_live_wal = exists(&wal_path)?;
        if has_live_wal != exists(&companion(path, "-shm"))? {
            return Err(source_busy());
        }
        #[cfg(windows)]
        let wal = if has_live_wal {
            use std::os::windows::fs::OpenOptionsExt;
            const SHARE_READ: u32 = 0x1;
            const SHARE_WRITE: u32 = 0x2;
            Some(
                File::options()
                    .read(true)
                    // Allow SQLite reads and writes while pinning the current WAL path.
                    .share_mode(SHARE_READ | SHARE_WRITE)
                    .open(&wal_path)
                    .map_err(|_| source_busy())?,
            )
        } else {
            None
        };
        Ok(Self {
            file,
            has_live_wal,
            #[cfg(windows)]
            _wal: wal,
        })
    }

    fn stabilize_closed(
        &self,
        source: &Path,
        parent: &Path,
        windows_acl_helper: Option<&Path>,
    ) -> Result<tempfile::NamedTempFile> {
        let mut cold = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
        files::protect_temporary(cold.path(), windows_acl_helper)?;
        let mut source_file = &self.file;
        io::copy(&mut source_file, cold.as_file_mut()).map_err(io_error)?;
        source_file.rewind().map_err(io_error)?;
        if digest(source_file)? != digest(cold.reopen().map_err(io_error)?)? {
            return Err(source_busy());
        }
        check_sidecars(source, false).map_err(|_| source_busy())?;
        Ok(cold)
    }
}

/// Check a standalone copy without editing it. Supply the hash from its snapshot receipt.
pub fn validate(path: &Path, expected_sha256: &str) -> Result<Receipt> {
    verified_snapshot(path, expected_sha256, |_, receipt| Ok(receipt))
}

/// Count records in a verified standalone snapshot without opening a native store
/// or exposing record bodies. Artifact counts describe inventory, not eligibility.
pub fn plan(path: &Path, expected_sha256: &str) -> Result<Plan> {
    verified_snapshot(path, expected_sha256, |db, receipt| {
        let artifact_records = db
            .query_row(
                "SELECT COUNT(*) FROM records WHERE kind = 'artifact'",
                [],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        Ok(Plan {
            other_records: receipt.schema.counts["records"] - artifact_records,
            artifact_records,
            snapshot: receipt,
        })
    })
}

fn verified_snapshot<T>(
    path: &Path,
    expected_sha256: &str,
    read: impl FnOnce(&Connection, Receipt) -> Result<T>,
) -> Result<T> {
    if expected_sha256.len() != 64 || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(EngineError::new(
            "invalid_digest",
            "Expected the 64-digit SHA-256 from the snapshot receipt.",
        ));
    }
    inspect_snapshot_with(path, |db, receipt| {
        if !receipt.sha256.eq_ignore_ascii_case(expected_sha256) {
            return Err(EngineError::new(
                "snapshot_digest_mismatch",
                "Snapshot bytes differ from the recorded SHA-256.",
            ));
        }
        read(db, receipt)
    })
}

fn copy_database(source: &Connection, output: &mut Connection) -> Result<()> {
    let backup = Backup::new(source, output).map_err(sql_error)?;
    let mut blocked = None;
    loop {
        match backup.step(128).map_err(sql_error)? {
            StepResult::Done => return Ok(()),
            StepResult::More => blocked = None,
            _ => {
                if blocked.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(5) {
                    return Err(EngineError::new(
                        "snapshot_busy",
                        "Could not acquire the SQLite backup lock.",
                    ));
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn inspect_snapshot(path: &Path) -> Result<Receipt> {
    inspect_snapshot_with(path, |_, receipt| Ok(receipt))
}

fn inspect_snapshot_with<T>(
    path: &Path,
    read: impl FnOnce(&Connection, Receipt) -> Result<T>,
) -> Result<T> {
    let path = sqlite_file(path)?;
    check_sidecars(&path, false)?;
    let mut db = Connection::open_with_flags(&path, read_flags()).map_err(sql_error)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(sql_error)?;
    let tx = db.transaction().map_err(sql_error)?;
    let schema = inspect(&tx)?;
    let mode: String = tx
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .map_err(sql_error)?;
    let integrity: String = tx
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .map_err(sql_error)?;
    let has_orphans: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    if mode != "delete" || integrity != "ok" || has_orphans {
        return Err(invalid_snapshot());
    }

    // Hash these bytes while the read transaction excludes SQLite writers.
    let (sha256, bytes) = digest(File::open(&path).map_err(io_error)?)?;
    read(
        &tx,
        Receipt {
            format: FORMAT,
            version: 1,
            sha256,
            bytes,
            schema,
        },
    )
}

fn digest(mut file: impl Read) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let bytes = io::copy(&mut file, &mut hash).map_err(io_error)?;
    Ok((format!("{:x}", hash.finalize()), bytes))
}

fn structural_signature(db: &Connection) -> Result<Vec<String>> {
    let mut statement = db
        .prepare(include_str!("migration/schema-shape.sql"))
        .map_err(sql_error)?;
    let rows = statement
        .query_map([], |row| row.get(0))
        .map_err(sql_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
}

fn verify_structure(db: &Connection, has_project_kind_index: bool) -> Result<()> {
    let reference = Connection::open_in_memory().map_err(sql_error)?;
    reference
        .execute_batch(include_str!("migration/workspace-de1b590.sql"))
        .map_err(sql_error)?;
    if has_project_kind_index {
        reference
            .execute_batch("CREATE INDEX records_project_kind ON records(project_id,kind,sequence)")
            .map_err(sql_error)?;
    }
    if structural_signature(db)? != structural_signature(&reference)? {
        return Err(unsupported_schema());
    }
    Ok(())
}

fn inspect(db: &Connection) -> Result<Schema> {
    let application_id = db
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .map_err(sql_error)?;
    let user_version = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sql_error)?;
    if application_id != 0 || user_version != 0 {
        return Err(unsupported_schema());
    }

    let mut query = db
        .prepare(
            "SELECT type,name,sql FROM sqlite_schema
                  WHERE name NOT GLOB 'sqlite_*' ORDER BY type,name",
        )
        .map_err(sql_error)?;
    let objects = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(sql_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql_error)?;
    if !objects
        .iter()
        .map(|(kind, name, _)| (kind.as_str(), name.as_str()))
        // The parent workspace predates the optional lookup index. Its tables,
        // constraints and records have the same format as the indexed layout.
        .filter(|object| *object != PROJECT_KIND_INDEX)
        .eq(REQUIRED_OBJECTS.iter().copied())
    {
        return Err(unsupported_schema());
    }
    verify_structure(
        db,
        objects
            .iter()
            .any(|(kind, name, _)| (kind.as_str(), name.as_str()) == PROJECT_KIND_INDEX),
    )?;
    let mut digest = Sha256::new();
    for (kind, name, sql) in objects {
        for item in [kind, name, sql] {
            digest.update(item.as_bytes());
            digest.update([0]);
        }
    }

    let mut counts = BTreeMap::new();
    for &table in TABLES {
        let count = db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .map_err(sql_error)?;
        counts.insert(table, count);
    }
    Ok(Schema {
        application_id,
        user_version,
        schema_sha256: format!("{:x}", digest.finalize()),
        counts,
    })
}

fn read_flags() -> OpenFlags {
    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW
}

fn sqlite_file(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path).map_err(|_| path_error())?;
    let parent = path
        .parent()
        .ok_or_else(path_error)?
        .canonicalize()
        .map_err(io_error)?;
    let path = parent.join(path.file_name().ok_or_else(path_error)?);
    if !fs::symlink_metadata(&path).is_ok_and(|info| info.is_file()) {
        return Err(path_error());
    }
    let mut header = [0; 100];
    File::open(&path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(io_error)?;
    if &header[..16] != b"SQLite format 3\0" {
        return Err(unsupported_schema());
    }
    Ok(path)
}

fn check_sidecars(path: &Path, allow_wal: bool) -> Result<()> {
    for suffix in ["-journal", "-shm", "-wal"] {
        match fs::symlink_metadata(companion(path, suffix)) {
            Ok(info) if allow_wal && suffix != "-journal" && info.is_file() => (),
            Ok(_) => return Err(path_error()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(())
}

fn companion(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

fn destination_exists() -> EngineError {
    EngineError::new(
        "snapshot_exists",
        "The snapshot destination already exists.",
    )
}

fn path_error() -> EngineError {
    EngineError::new(
        "snapshot_path",
        "Expected a readable SQLite file and a fresh standalone destination in a private directory.",
    )
}

fn io_error(_: io::Error) -> EngineError {
    EngineError::new(
        "snapshot_io",
        "Could not read or write the workspace snapshot.",
    )
}

fn sql_error(_: rusqlite::Error) -> EngineError {
    EngineError::new(
        "snapshot_sqlite",
        "Could not read a stable workspace snapshot. Leave the active writer available or close it normally and retry.",
    )
}

fn source_busy() -> EngineError {
    EngineError::new(
        "snapshot_busy",
        "The workspace changed while the snapshot opened. Retry after the writer is ready or has shut down normally.",
    )
}

fn unsupported_schema() -> EngineError {
    EngineError::new(
        "unsupported_legacy_schema",
        "Expected the legacy Athena workspace database schema.",
    )
}

fn invalid_snapshot() -> EngineError {
    EngineError::new(
        "invalid_snapshot",
        "Snapshot failed the integrity, schema, or row-count check.",
    )
}
