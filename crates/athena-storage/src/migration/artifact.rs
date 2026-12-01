//! Opt-in transfer of one verified legacy analysis result from a standalone snapshot.
use super::{check_sidecars, inspect_snapshot_with, io_error, path_error, sqlite_file};
use crate::{files, publication, sql_error, DesktopStore, Result, Store};
use athena_core::EngineError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, path::Path};
use tempfile::NamedTempFile;

const FILE_LIMIT: usize = 1024 * 1024; // AnalysisFiles.fileBytes
const SCHEMA: &str = include_str!("artifact.sql");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Artifact {
    id: String,
    project_id: String,
    session_id: String,
    version: String,
    status: String,
    task_id: String,
    process_id: String,
    file: File,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    kind: String,
    task_id: String,
    attempt_id: String,
    id: String,
    project_id: String,
    session_id: String,
    version_id: String,
    name: String,
    mime_type: String,
    bytes: usize,
    sha256: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedArtifact {
    pub source_project: String,
    pub source_session: String,
    pub artifact_id: String,
    pub source_version: String,
    pub snapshot_sha256: String,
    pub publication: publication::Receipt,
}

fn invalid() -> EngineError {
    EngineError::new("legacy_artifact_invalid", "Select a completed analysis CSV, JSON, Markdown or plain-text artifact from this project and snapshot.")
}
fn in_use() -> EngineError {
    EngineError::new("legacy_import_in_use", "The imported project is selected or contains native work. Preserve the project and its source receipts.")
}
fn mismatch() -> EngineError {
    EngineError::new(
        "legacy_artifact_digest_mismatch",
        "The supplied artifact bytes differ from the selected legacy receipt.",
    )
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}
fn project_id(snapshot: &str, project: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(snapshot.as_bytes());
    hash.update([0]);
    hash.update(project.as_bytes());
    format!("legacy-project-{:x}", hash.finalize())
}

// Keep the hashed database and the queried rows on the same private copy even if the
// operator replaces the source pathname between opening SQLite and reading its digest.
pub(super) fn stage_snapshot(store: &Store, source: &Path) -> Result<NamedTempFile> {
    let source = sqlite_file(source)?;
    check_sidecars(&source, false)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
    }
    let source = options.open(source).map_err(io_error)?;
    let observed = source.metadata().map_err(io_error)?;
    if !observed.is_file() {
        return Err(path_error());
    }
    let directory = store.path.parent().ok_or_else(path_error)?;
    let mut copy = NamedTempFile::new_in(directory).map_err(io_error)?;
    files::protect_temporary(copy.path(), store.windows_acl_helper.as_deref())?;
    let size = std::io::copy(
        &mut source.take(observed.len().saturating_add(1)),
        copy.as_file_mut(),
    )
    .map_err(io_error)?;
    if size != observed.len() {
        return Err(super::invalid_snapshot());
    }
    Ok(copy)
}

impl DesktopStore {
    pub fn import_legacy_artifact(
        &self,
        snapshot: &Path,
        expected_snapshot: &str,
        project: &str,
        id: &str,
        input: impl Read,
    ) -> Result<ImportedArtifact> {
        if !valid_id(project) || !valid_id(id) {
            return Err(invalid());
        }
        let private_copy = stage_snapshot(self.journal(), snapshot)?;
        let (snapshot_sha, project_name, file) = inspect_snapshot_with(
            private_copy.path(),
            |db, receipt| {
                if !receipt.sha256.eq_ignore_ascii_case(expected_snapshot) {
                    return Err(EngineError::new(
                        "snapshot_digest_mismatch",
                        "Snapshot bytes differ from the recorded SHA-256.",
                    ));
                }
                let (name,body,session):(String,String,String)=db.query_row(
                "SELECT json_extract(p.body,'$.name'),r.body,r.session_id FROM records r
                 JOIN projects p ON p.id=r.project_id JOIN sessions s ON s.id=r.session_id AND s.project_id=p.id
                 WHERE r.kind='artifact' AND r.project_id=?1 AND r.id=?2 AND octet_length(r.body)<=1048576
                 AND json_extract(p.body,'$.id')=p.id", params![project,id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
            ).optional().map_err(|_|invalid())?.ok_or_else(invalid)?;
                crate::desktop::checked_name(&name)?;
                let row: Artifact = serde_json::from_str(&body).map_err(|_| invalid())?;
                let file = row.file;
                let suffix = file
                    .name
                    .rsplit_once('.')
                    .map(|(_, suffix)| suffix.to_ascii_lowercase());
                if row.id != id
                    || row.project_id != project
                    || row.session_id != session
                    || row.status != "ready"
                    || row.task_id != file.task_id
                    || row.process_id != file.attempt_id
                    || row.version != file.version_id
                    || file.kind != "analysis"
                    || file.id != id
                    || file.project_id != project
                    || file.session_id != session
                    || !valid_id(&file.version_id)
                    || file.bytes > FILE_LIMIT
                    || !matches!(
                        (suffix.as_deref(), file.mime_type.as_str()),
                        (Some("csv"), "text/csv")
                            | (Some("json"), "application/json")
                            | (Some("txt"), "text/plain")
                            | (Some("md"), "text/markdown")
                    )
                {
                    return Err(invalid());
                }
                Ok((receipt.sha256, name, file))
            },
        )?;
        let mut bytes = Vec::new();
        input
            .take((file.bytes + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| mismatch())?;
        let sha = format!("{:x}", Sha256::digest(&bytes));
        if bytes.len() != file.bytes || sha != file.sha256 {
            return Err(mismatch());
        }
        let edition = publication::Publication {
            name: &file.name,
            media_type: &file.mime_type,
            bytes: &bytes,
        };
        publication::validate(&edition)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
        if file.mime_type == "application/json" {
            serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
                .map_err(|_| invalid())?;
        }
        let destination = project_id(&snapshot_sha, project);
        let mut store = self.journal().state()?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(publication::SCHEMA).map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM imported_legacy_projects
             WHERE project=?1 AND snapshot_sha256=?2 AND source_project=?3)",
                params![destination, snapshot_sha, project],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if !exists {
            tx.execute(
                "INSERT INTO desktop_projects(id,name) VALUES(?1,?2)",
                params![destination, project_name],
            )
            .map_err(sql_error)?;
            tx.execute(
                "INSERT INTO imported_legacy_projects(project,snapshot_sha256,source_project,source_name)
                 VALUES(?1,?2,?3,?4)",
                params![destination, snapshot_sha, project, project_name],
            ).map_err(sql_error)?;
        }
        let prior: Option<(i64, bool)> = tx.query_row(
            "SELECT p.version,p.bytes=?3 AND p.media_type=?4 AND p.digest=?5 AND p.name=?6 AND i.source_version=?7
             FROM imported_legacy_artifacts i JOIN native_publications p USING(project,name,version)
             WHERE i.project=?1 AND i.artifact=?2",
            params![destination, id, bytes, file.mime_type, sha, file.name, file.version_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(sql_error)?;
        let publication = match prior {
            Some((version, true)) => publication::Receipt {
                project: destination,
                name: file.name,
                version: version as u64,
                media_type: file.mime_type,
                session: None,
                run: None,
                sha256: sha,
                size: bytes.len(),
            },
            Some((_, false)) => return Err(mismatch()),
            None => {
                let result = publication::insert_publication(
                    &tx,
                    &destination,
                    edition.name,
                    edition.media_type,
                    (None, None),
                    &bytes,
                )?;
                tx.execute(
                    "INSERT INTO imported_legacy_artifacts(project,artifact,source_session,source_version,name,version,digest)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![destination, id, file.session_id, file.version_id, file.name, result.version as i64, sha],
                ).map_err(sql_error)?;
                result
            }
        };
        tx.commit().map_err(sql_error)?;
        Ok(ImportedArtifact {
            source_project: project.into(),
            source_session: file.session_id,
            artifact_id: id.into(),
            source_version: file.version_id,
            snapshot_sha256: snapshot_sha,
            publication,
        })
    }

    /// Keep all changes transactional. Existing project references prevent removal even when their payload uses a JSON receipt.
    pub fn undo_legacy_artifact_project(&self, source: &str, snapshot: &str) -> Result<String> {
        let snapshot = snapshot.to_ascii_lowercase();
        let project = project_id(&snapshot, source);
        let mut store = self.journal().state()?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(publication::SCHEMA).map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let untouched: Option<bool> = tx
            .query_row(
                "SELECT p.name=i.source_name AND p.model IS NULL AND p.active_session IS NULL
             FROM imported_legacy_projects i JOIN desktop_projects p ON p.id=i.project
             WHERE i.project=?1 AND i.snapshot_sha256=?2 AND i.source_project=?3",
                params![project, snapshot, source],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql_error)?;
        match untouched {
            None => return Err(invalid()),
            Some(false) => return Err(in_use()),
            Some(true) => {}
        }
        let extra: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM native_publications p WHERE p.project=?1 AND NOT EXISTS(
             SELECT 1 FROM imported_legacy_artifacts i WHERE i.project=p.project AND i.name=p.name
             AND i.version=p.version AND i.digest=p.digest AND p.run IS NULL AND p.session IS NULL))",
            [&project], |r| r.get(0),
        ).map_err(sql_error)?;
        if extra {
            return Err(in_use());
        }
        tx.execute(
            "DELETE FROM imported_legacy_artifacts WHERE project=?1",
            [&project],
        )
        .map_err(sql_error)?;
        tx.execute(
            "DELETE FROM native_publications WHERE project=?1",
            [&project],
        )
        .map_err(sql_error)?;
        tx.execute(
            "DELETE FROM imported_legacy_projects WHERE project=?1",
            [&project],
        )
        .map_err(sql_error)?;
        // All native project-owned work and the desktop selection use foreign keys. An independent edition also retains its project row.
        tx.execute("DELETE FROM desktop_projects WHERE id=?1", [&project])
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(ref e, _)
                    if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY =>
                {
                    in_use()
                }
                _ => sql_error(error),
            })?;
        tx.commit().map_err(sql_error)?;
        Ok(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn replacing_the_operator_snapshot_cannot_change_a_staged_read() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("private/native.sqlite")).unwrap();
        let original = temp.path().join("snapshot.sqlite");
        let replacement = temp.path().join("next.sqlite");
        for (path, value) in [(&original, "original"), (&replacement, "replacement")] {
            let db = Connection::open(path).unwrap();
            db.execute("CREATE TABLE sample(value TEXT)", []).unwrap();
            db.execute("INSERT INTO sample(value) VALUES(?1)", [value])
                .unwrap();
        }
        let copy = stage_snapshot(&store, &original).unwrap();
        let hash_before = Sha256::digest(std::fs::read(&original).unwrap());
        std::fs::rename(&replacement, &original).unwrap();
        assert_eq!(
            Sha256::digest(std::fs::read(copy.path()).unwrap()),
            hash_before
        );
        let db = Connection::open_with_flags(copy.path(), super::super::read_flags()).unwrap();
        assert_eq!(
            db.query_row("SELECT value FROM sample", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "original"
        );
        assert_ne!(
            Sha256::digest(std::fs::read(original).unwrap()),
            hash_before
        );
    }
}
