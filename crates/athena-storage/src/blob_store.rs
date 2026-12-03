//! Managed scientific payloads. The host supplies an authorized project ID on each call.
//! Use a dedicated, application-owned local directory. Only this store should mutate it.
use crate::{dataset_registry::DatasetRegistry, files, sql_error, Result};
use athena_core::EngineError;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const CHUNK_BYTES: usize = 256 * 1024;
const STAGE: &str = ".athena-stage-";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRef {
    pub sha256: String,
    pub size_bytes: u64,
    pub media_type: String,
    pub project_id: String,
    /// Content-addressed objects have one immutable version. Dataset versions advance separately.
    pub version: u64,
    /// Unix timestamp in seconds.
    pub created_at: i64,
}

/// Limits include payload bytes in staging. Use the same policy for all writers to a store.
#[derive(Clone, Copy, Debug, Default)]
pub struct StoreQuota {
    pub per_project_bytes: Option<u64>,
    pub store_bytes: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct ScientificBlobStore {
    root: PathBuf,
    quota: StoreQuota,
    windows_acl_helper: Option<PathBuf>,
}

fn io_error(e: io::Error) -> EngineError {
    EngineError::new("blob_io", format!("Scientific blob I/O failed: {e}"))
}
fn integrity() -> EngineError {
    EngineError::new("blob_integrity", "Scientific blob integrity check failed.")
}
fn invalid() -> EngineError {
    EngineError::new(
        "invalid_blob_request",
        "Invalid scientific storage identifier, metadata or byte range.",
    )
}
pub(crate) fn validate_id(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 128
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn validate_sha(s: &str) -> Result<()> {
    if s.len() != 64 || !s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')) {
        return Err(invalid());
    }
    Ok(())
}
fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(EngineError::new(
            "blob_cancelled",
            "Scientific blob operation cancelled.",
        ));
    }
    Ok(())
}

// Flat generated filenames also isolate projects on case-insensitive filesystems.
fn filename(project: &str, sha: &str) -> String {
    format!("blob-{:x}-{sha}", Sha256::digest(project.as_bytes()))
}

pub(crate) fn blob_metadata(db: &Connection, project: &str, sha: &str) -> Result<BlobRef> {
    validate_id(project)?;
    validate_sha(sha)?;
    db.query_row(
        "SELECT size,media,created FROM scientific_blobs WHERE project=?1 AND sha=?2",
        params![project, sha],
        |r| {
            Ok(BlobRef {
                sha256: sha.into(),
                size_bytes: r.get::<_, i64>(0)? as u64,
                media_type: r.get(1)?,
                project_id: project.into(),
                version: 1,
                created_at: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(sql_error)?
    .ok_or_else(|| EngineError::new("blob_not_found", "Blob unavailable in this project."))
}

impl ScientificBlobStore {
    pub fn open(root: &Path, quota: StoreQuota) -> Result<Self> {
        Self::open_with_helper(root, quota, None)
    }

    pub fn open_with_helper(
        root: &Path,
        quota: StoreQuota,
        windows_acl_helper: Option<&Path>,
    ) -> Result<Self> {
        let root = files::private_directory(
            &std::path::absolute(root).map_err(io_error)?,
            true,
            windows_acl_helper,
        )?;
        // Closing an unrelated descriptor for a live SQLite file on Unix can release
        // another connection's POSIX record locks. Inspect the header through SQLite.
        let path = root.join("registry.sqlite");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                files::initialize(&path, &root, windows_acl_helper)?
            }
            Err(e) => return Err(io_error(e)),
            Ok(_) => {}
        }
        let store = Self {
            root,
            quota,
            windows_acl_helper: windows_acl_helper.map(Path::to_owned),
        };
        let mut db = store.connect()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let (application, version): (i64, i64) = tx
            .query_row(
                "SELECT application_id,user_version FROM pragma_application_id,pragma_user_version",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql_error)?;
        if application != 0x4154_4841 || version != 1 {
            return Err(crate::invalid_store());
        }
        tx.execute_batch(include_str!("scientific.sql"))
            .map_err(sql_error)?;
        store.sweep_files(&tx)?;
        tx.commit().map_err(sql_error)?;
        Ok(store)
    }

    pub(crate) fn connect(&self) -> Result<Connection> {
        files::private_directory(&self.root, false, self.windows_acl_helper.as_deref())?;
        let registry = self.root.join("registry.sqlite");
        files::validate_file(&registry, self.windows_acl_helper.as_deref())?;
        let db = Connection::open_with_flags(
            registry,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(sql_error)?;
        db.busy_timeout(Duration::from_secs(30))
            .map_err(sql_error)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA temp_store=FILE;").map_err(sql_error)?;
        Ok(db)
    }

    /// Immutable byte extent and media type used to plan bounded scientific windows.
    pub fn metadata(&self, project: &str, sha: &str) -> Result<BlobRef> {
        blob_metadata(&self.connect()?, project, sha)
    }

    // Anchor trusted build receipts to the source in its project-local registry.
    // Publish only after the immutable companion has been durably written.
    pub(crate) fn companion_receipt(
        &self,
        project: &str,
        source: &str,
        layout: &str,
        build: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let db = self.connect()?;
        if let Some(receipt) = db.query_row(
            "SELECT receipt FROM scientific_companions WHERE project=?1 AND sha=?2 AND layout=?3",
            params![project, source, layout], |row| row.get(0),
        ).optional().map_err(sql_error)? {
            return Ok(receipt);
        }
        let receipt = build()?;
        db.execute(
            "INSERT INTO scientific_companions(project,sha,layout,receipt) VALUES(?1,?2,?3,?4)
             ON CONFLICT(project,sha,layout) DO NOTHING",
            params![project, source, layout, receipt],
        )
        .map_err(sql_error)?;
        Ok(receipt)
    }

    /// Committed bytes in this project, including unregistered imports.
    pub fn project_bytes(&self, project: &str) -> Result<u64> {
        validate_id(project)?;
        self.connect()?
            .query_row(
                "SELECT COALESCE(SUM(size),0) FROM scientific_blobs WHERE project=?1",
                [project],
                |row| row.get::<_, i64>(0),
            )
            .map_err(sql_error)?
            .try_into()
            .map_err(|_| integrity())
    }

    pub fn registry(&self) -> DatasetRegistry<'_> {
        DatasetRegistry(self)
    }

    pub fn import(
        &self,
        project: &str,
        media_type: &str,
        input: impl Read,
        cancel: &AtomicBool,
    ) -> Result<BlobRef> {
        self.ingest(project, media_type, input, cancel, None, |_, _| Ok(()))
    }

    /// Restore a single backed-up object with its original metadata. The expected
    /// reference is trusted backup metadata, and must belong to the authorized project.
    pub fn restore(
        &self,
        project: &str,
        expected: &BlobRef,
        input: impl Read,
        cancel: &AtomicBool,
    ) -> Result<BlobRef> {
        validate_sha(&expected.sha256)?;
        if expected.project_id != project || expected.version != 1 {
            return Err(invalid());
        }
        self.ingest(
            project,
            &expected.media_type,
            input,
            cancel,
            Some(expected),
            |_, _| Ok(()),
        )
    }

    pub(crate) fn ingest(
        &self,
        project: &str,
        media: &str,
        mut input: impl Read,
        cancel: &AtomicBool,
        expected: Option<&BlobRef>,
        register: impl FnOnce(&Connection, &BlobRef) -> Result<()>,
    ) -> Result<BlobRef> {
        validate_id(project)?;
        if media.is_empty() || media.len() > 255 || media.chars().any(char::is_control) {
            return Err(invalid());
        }
        check_cancel(cancel)?;
        let mut db = self.connect()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        // A previously interrupted commit or sweep may still occupy physical space.
        if self.quota.per_project_bytes.is_some() || self.quota.store_bytes.is_some() {
            self.sweep_files(&tx)?;
        }
        let (used, total): (i64, i64) = tx
            .query_row(
                "SELECT COALESCE(SUM(size) FILTER(WHERE project=?1),0), COALESCE(SUM(size),0)
             FROM scientific_blobs",
                [project],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(sql_error)?;
        let capacity = self
            .quota
            .per_project_bytes
            .unwrap_or(u64::MAX)
            .saturating_sub(used as u64)
            .min(
                self.quota
                    .store_bytes
                    .unwrap_or(u64::MAX)
                    .saturating_sub(total as u64),
            );
        // Keep chunk metadata bounded in RAM even for multi-terabyte imports.
        tx.execute_batch(
            "CREATE TEMP TABLE incoming(ordinal INTEGER PRIMARY KEY, digest BLOB NOT NULL)",
        )
        .map_err(sql_error)?;
        let mut stage = tempfile::Builder::new()
            .prefix(STAGE)
            .rand_bytes(16)
            .tempfile_in(&self.root)
            .map_err(io_error)?;
        files::protect_temporary(stage.path(), self.windows_acl_helper.as_deref())?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buffer = vec![0; CHUNK_BYTES];
        loop {
            let mut filled = 0;
            while filled < buffer.len() {
                check_cancel(cancel)?;
                let n = match input.read(&mut buffer[filled..]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result.map_err(io_error)?,
                };
                if n == 0 {
                    break;
                }
                filled += n;
                if filled as u64 > capacity - size {
                    return Err(EngineError::new(
                        "blob_quota",
                        "Scientific payload quota exceeded.",
                    ));
                }
            }
            check_cancel(cancel)?;
            if filled == 0 {
                break;
            }
            let chunk = &buffer[..filled];
            stage.write_all(chunk).map_err(io_error)?;
            hash.update(chunk);
            tx.execute(
                "INSERT INTO incoming VALUES (?1,?2)",
                params![
                    (size / CHUNK_BYTES as u64) as i64,
                    &Sha256::digest(chunk)[..]
                ],
            )
            .map_err(sql_error)?;
            size += filled as u64;
            if filled < CHUNK_BYTES {
                break;
            }
        }
        let sha = format!("{:x}", hash.finalize());
        if expected.is_some_and(|b| b.size_bytes != size || b.sha256 != sha) {
            return Err(integrity());
        }
        let name = filename(project, &sha);
        let size = i64::try_from(size).map_err(|_| invalid())?;
        tx.execute(
            "INSERT INTO scientific_blobs (project,sha,size,media,created,filename)
             VALUES (?1,?2,?3,?4,COALESCE(?5,unixepoch()),?6)
             ON CONFLICT(project,sha) DO NOTHING",
            params![
                project,
                sha,
                size,
                media,
                expected.map(|b| b.created_at),
                name
            ],
        )
        .map_err(sql_error)?;
        tx.execute(
            "INSERT OR IGNORE INTO scientific_chunks SELECT ?1,?2,ordinal,digest FROM incoming",
            params![project, sha],
        )
        .map_err(sql_error)?;
        let blob = blob_metadata(&tx, project, &sha)?;
        if expected.is_some_and(|e| *e != blob) {
            return Err(integrity());
        }
        register(&tx, &blob)?;
        stage.as_file().sync_all().map_err(io_error)?;
        check_cancel(cancel)?;
        stage
            .persist(self.root.join(name))
            .map_err(|e| io_error(e.error))?;
        #[cfg(unix)]
        File::open(&self.root)
            .and_then(|dir| dir.sync_all())
            .map_err(io_error)?;
        // If publication fails after rename, recovery can remove the unindexed file.
        tx.commit().map_err(sql_error)?;
        Ok(blob)
    }

    fn open_payload(&self, blob: &BlobRef) -> Result<File> {
        let path = self.root.join(filename(&blob.project_id, &blob.sha256));
        files::validate_file(&path, self.windows_acl_helper.as_deref())?;
        let mut options = File::options();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
        }
        let file = options.open(path).map_err(io_error)?;
        if file.metadata().map_err(io_error)?.len() != blob.size_bytes {
            return Err(integrity());
        }
        Ok(file)
    }

    /// Read an exact byte window (including binary signals or CSV fragments).
    /// All intersecting chunks are authenticated before returning any bytes.
    pub fn read_range(&self, project: &str, sha: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        self.read_range_cancellable(project, sha, offset, len, &AtomicBool::new(false))
    }

    pub fn read_range_cancellable(
        &self,
        project: &str,
        sha: &str,
        offset: u64,
        len: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>> {
        if len > CHUNK_BYTES {
            return Err(invalid());
        }
        check_cancel(cancel)?;
        let mut db = self.connect()?;
        let tx = db.transaction().map_err(sql_error)?;
        let blob = blob_metadata(&tx, project, sha)?;
        let end = offset
            .checked_add(len as u64)
            .filter(|v| *v <= blob.size_bytes)
            .ok_or_else(invalid)?;
        let mut file = self.open_payload(&blob)?;
        let mut pos = offset - offset % CHUNK_BYTES as u64;
        file.seek(SeekFrom::Start(pos)).map_err(io_error)?;
        let mut out = Vec::with_capacity(len);
        let mut buffer = vec![0; CHUNK_BYTES];
        while len != 0 && pos < end {
            check_cancel(cancel)?;
            let n = (blob.size_bytes - pos).min(CHUNK_BYTES as u64) as usize;
            file.read_exact(&mut buffer[..n]).map_err(io_error)?;
            let digest: Vec<u8> = tx.query_row(
                "SELECT digest FROM scientific_chunks WHERE project=?1 AND sha=?2 AND ordinal=?3",
                params![project, sha, (pos / CHUNK_BYTES as u64) as i64],
                |r| r.get(0),
            ).map_err(sql_error)?;
            if digest != Sha256::digest(&buffer[..n])[..] {
                return Err(integrity());
            }
            out.extend_from_slice(
                &buffer[offset.saturating_sub(pos) as usize..(end - pos).min(n as u64) as usize],
            );
            pos += n as u64;
        }
        check_cancel(cancel)?;
        Ok(out)
    }

    /// Stream a backup and check the complete digest. Discard the sink on error.
    /// Retain the returned reference alongside the payload for restore.
    pub fn backup(
        &self,
        project: &str,
        sha: &str,
        mut output: impl Write,
        cancel: &AtomicBool,
    ) -> Result<BlobRef> {
        let mut db = self.connect()?;
        let tx = db.transaction().map_err(sql_error)?;
        let blob = blob_metadata(&tx, project, sha)?;
        let mut file = self.open_payload(&blob)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; CHUNK_BYTES];
        let mut remaining = blob.size_bytes;
        while remaining > 0 {
            check_cancel(cancel)?;
            let n = remaining.min(CHUNK_BYTES as u64) as usize;
            file.read_exact(&mut buffer[..n]).map_err(io_error)?;
            hash.update(&buffer[..n]);
            output.write_all(&buffer[..n]).map_err(io_error)?;
            remaining -= n as u64;
        }
        check_cancel(cancel)?;
        if format!("{:x}", hash.finalize()) != sha {
            return Err(integrity());
        }
        output.flush().map_err(io_error)?;
        Ok(blob)
    }

    pub fn verify(&self, project: &str, sha: &str, cancel: &AtomicBool) -> Result<()> {
        self.backup(project, sha, io::sink(), cancel).map(drop)
    }

    /// Remove unregistered objects. All historical dataset versions are roots.
    pub fn collect_garbage(&self, project: &str) -> Result<usize> {
        validate_id(project)?;
        let mut db = self.connect()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let removed = tx
            .execute(
                "DELETE FROM scientific_blobs AS b WHERE project=?1 AND NOT EXISTS
            (SELECT 1 FROM scientific_datasets d WHERE d.project=b.project AND d.sha=b.sha)",
                [project],
            )
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        // Only unlink after the deletion is durable. Recheck under a fresh writer
        // reservation in case a concurrent import has already re-published a blob.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        self.sweep_files(&tx)?;
        tx.commit().map_err(sql_error)?;
        Ok(removed)
    }

    fn sweep_files(&self, db: &Connection) -> Result<()> {
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let stage = name
                .strip_prefix(STAGE)
                .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_alphanumeric()));
            let payload = name
                .strip_prefix("blob-")
                .and_then(|s| s.split_once('-'))
                .is_some_and(|(p, s)| validate_sha(p).is_ok() && validate_sha(s).is_ok());
            if !stage && !payload {
                continue;
            }
            if payload
                && db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM scientific_blobs WHERE filename=?1)",
                        [name],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(sql_error)?
            {
                continue;
            }
            fs::remove_file(entry.path()).map_err(io_error)?;
        }
        Ok(())
    }
}
