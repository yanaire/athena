//! Immutable project editions. Payload and receipt are committed together.
use crate::{sql_error, DesktopStore, Result};
use athena_core::EngineError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS native_publications (
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    name TEXT NOT NULL, version INTEGER NOT NULL CHECK(version>0),
    media_type TEXT NOT NULL, session TEXT, run TEXT REFERENCES runs(run),
    digest TEXT NOT NULL, bytes BLOB NOT NULL, created_at INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY(project,name,version), FOREIGN KEY(project,session) REFERENCES desktop_sessions(project,session),
    CHECK((session IS NULL) = (run IS NULL))
) STRICT";
pub const MAX_PUBLICATION_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub project: String,
    pub name: String,
    pub version: u64,
    pub media_type: String,
    pub session: Option<String>,
    pub run: Option<String>,
    pub sha256: String,
    pub size: usize,
}

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_publication",
        "Expected a bounded artifact with a simple name and a media type.",
    )
}

impl DesktopStore {
    /// A trusted host supplies the authenticated project and optional producing run.
    /// Unattributed user imports are distinct from runtime-produced artifacts.
    pub fn publish(
        &self,
        project: &str,
        name: &str,
        media_type: &str,
        producer: Option<(&str, &str)>,
        bytes: &[u8],
    ) -> Result<Receipt> {
        if name.is_empty()
            || name.len() > 180
            || name.starts_with('.')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || !matches!(
                media_type,
                "application/json"
                    | "application/pdf"
                    | "text/csv"
                    | "text/plain"
                    | "text/markdown"
                    | "application/x-tex"
                    | "application/x-bibtex"
                    | "image/png"
                    | "image/svg+xml"
            )
            || bytes.len() > MAX_PUBLICATION_BYTES
        {
            return Err(invalid());
        }
        self.require_project(project)?;
        let (session, run) = producer.unzip();
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        if let Some((session, run)) = producer {
            let authorized:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_sessions s JOIN runs r ON s.session=r.session WHERE s.project=? AND s.session=? AND r.run=? AND r.state='run.completed')",params![project,session,run],|r|r.get(0)).map_err(sql_error)?;
            if !authorized {
                return Err(EngineError::new(
                    "invalid_producer",
                    "Expected a completed run in this project.",
                ));
            }
        }
        let version:i64 = tx.query_row("INSERT INTO native_publications(project,name,version,media_type,session,run,digest,bytes) SELECT ?1,?2,COALESCE(MAX(version),0)+1,?3,?4,?5,?6,?7 FROM native_publications WHERE project=?1 AND name=?2 RETURNING version",
            params![project,name,media_type,session,run,sha256,bytes],|r|r.get(0)).map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(Receipt {
            project: project.to_owned(),
            name: name.to_owned(),
            version: version as u64,
            media_type: media_type.to_owned(),
            session: session.map(str::to_owned),
            run: run.map(str::to_owned),
            sha256,
            size: bytes.len(),
        })
    }

    pub fn publication(
        &self,
        project: &str,
        name: &str,
        version: u64,
    ) -> Result<(Receipt, Vec<u8>)> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let (receipt,bytes)=state.db.query_row("SELECT media_type,session,run,digest,length(bytes),bytes FROM native_publications WHERE project=? AND name=? AND version=?",params![project,name,i64::try_from(version).map_err(|_|invalid())?],|r| {
            let receipt=Receipt {project:project.into(),name:name.into(),version,media_type:r.get(0)?,session:r.get(1)?,run:r.get(2)?,sha256:r.get(3)?,size:r.get::<_,i64>(4)? as usize};
            Ok((receipt,r.get::<_,Vec<u8>>(5)?))
        }).optional().map_err(sql_error)?.ok_or_else(||EngineError::new("publication_not_found","Publication is unavailable in this project."))?;
        if receipt.size > MAX_PUBLICATION_BYTES
            || format!("{:x}", Sha256::digest(&bytes)) != receipt.sha256
        {
            return Err(EngineError::new(
                "integrity_error",
                "Published bytes failed their recorded digest.",
            ));
        }
        Ok((receipt, bytes))
    }
}
