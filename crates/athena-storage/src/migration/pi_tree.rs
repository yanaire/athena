//! Lossless import and recovery of a caller-selected Pi v3 session backup.
use crate::{files, sql_error, DesktopStore, Result};
use athena_core::EngineError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::Path,
};

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pi_tree_backups (
 project TEXT NOT NULL REFERENCES desktop_projects(id),
 session_id TEXT NOT NULL, sha256 TEXT NOT NULL, body BLOB NOT NULL,
 PRIMARY KEY(project,session_id,sha256)) STRICT";

#[derive(Debug, Serialize, PartialEq)]
pub struct PiTreeReceipt {
    pub session_id: String,
    pub sha256: String,
    pub bytes: usize,
    pub entries: usize,
    pub messages: usize,
    pub leaves: usize,
}

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_pi_tree",
        "Expected a complete, ordered Pi v3 session tree from a backup.",
    )
}

pub(super) fn id(entry: &Value) -> Result<&str> {
    entry["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        .ok_or_else(invalid)
}

pub(in crate::migration) fn inspect(bytes: &[u8], expected: &str) -> Result<PiTreeReceipt> {
    if bytes.len() > MAX_BYTES {
        return Err(EngineError::new(
            "pi_tree_limit",
            "Session backup exceeds the 32 MiB import limit.",
        ));
    }
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    if !sha256.eq_ignore_ascii_case(expected) {
        return Err(EngineError::new(
            "snapshot_digest_mismatch",
            "Session bytes differ from the recorded SHA-256.",
        ));
    }
    let mut lines = std::str::from_utf8(bytes).map_err(|_| invalid())?.lines();
    let header: Value =
        serde_json::from_str(lines.next().ok_or_else(invalid)?).map_err(|_| invalid())?;
    if header["type"] != "session"
        || header["version"] != 3
        || !header["cwd"].is_string()
        || !header["timestamp"].is_string()
    {
        return Err(invalid());
    }
    let session_id = id(&header)?.to_owned();
    let mut entries = HashSet::new();
    let mut parents = HashSet::new();
    let mut messages = 0;
    for line in lines {
        let entry: Value = serde_json::from_str(line).map_err(|_| invalid())?;
        let kind = entry["type"]
            .as_str()
            .filter(|kind| !kind.is_empty() && *kind != "session")
            .ok_or_else(invalid)?;
        if !entry["timestamp"].is_string() || entries.len() >= MAX_ENTRIES {
            return Err(invalid());
        }
        match entry.get("parentId") {
            Some(Value::Null) => {}
            Some(Value::String(parent)) if entries.contains(parent) => {
                parents.insert(parent.clone());
            }
            _ => return Err(invalid()),
        }
        if !entries.insert(id(&entry)?.to_owned()) {
            return Err(invalid());
        }
        if kind == "message" {
            if !entry["message"]["role"].is_string() {
                return Err(invalid());
            }
            messages += 1;
        }
    }
    Ok(PiTreeReceipt {
        session_id,
        sha256,
        bytes: bytes.len(),
        messages,
        entries: entries.len(),
        leaves: entries.len() - parents.len(),
    })
}

impl DesktopStore {
    /// Store original bytes privately. Raw Pi entries are never projected as native runs.
    pub fn import_pi_tree(
        &self,
        project: &str,
        expected: &str,
        source: impl Read,
    ) -> Result<PiTreeReceipt> {
        self.require_project(project)?;
        let mut bytes = Vec::new();
        source
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        let receipt = inspect(&bytes, expected)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let inserted = tx
            .execute(
                "INSERT INTO pi_tree_backups(project,session_id,sha256,body) VALUES(?1,?2,?3,?4)
             ON CONFLICT(project,session_id,sha256) DO NOTHING",
                params![project, receipt.session_id, receipt.sha256, bytes],
            )
            .map_err(sql_error)?;
        if inserted == 0 {
            let matches: bool = tx.query_row(
                "SELECT body=?4 FROM pi_tree_backups WHERE project=?1 AND session_id=?2 AND sha256=?3",
                params![project, receipt.session_id, receipt.sha256, bytes], |row|row.get(0)
            ).map_err(sql_error)?;
            if !matches {
                return Err(EngineError::new(
                    "integrity_error",
                    "Stored session bytes differ from the verified backup.",
                ));
            }
        }
        tx.commit().map_err(sql_error)?;
        Ok(receipt)
    }

    /// Recover a pinned tree into a new private file, without modifying its source.
    pub fn restore_pi_tree(
        &self,
        project: &str,
        session: &str,
        expected: &str,
        destination: &Path,
    ) -> Result<PiTreeReceipt> {
        let (receipt, body) = self.verified_pi_tree(project, session, expected)?;
        let dest = std::path::absolute(destination).map_err(super::io_error)?;
        let parent =
            files::private_directory(dest.parent().ok_or_else(super::path_error)?, false, None)?;
        let name = dest.file_name().ok_or_else(super::path_error)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&parent).map_err(super::io_error)?;
        files::protect_temporary(tmp.path(), None)?;
        tmp.write_all(&body)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(super::io_error)?;
        tmp.persist_noclobber(parent.join(name)).map_err(|err| {
            if err.error.kind() == std::io::ErrorKind::AlreadyExists {
                super::destination_exists()
            } else {
                super::io_error(err.error)
            }
        })?;
        Ok(receipt)
    }
    pub(super) fn verified_pi_tree(
        &self,
        project: &str,
        session: &str,
        expected: &str,
    ) -> Result<(PiTreeReceipt, Vec<u8>)> {
        self.require_project(project)?;
        let body: Vec<u8> = {
            let state = self.journal().state()?;
            state.db.execute_batch(SCHEMA).map_err(sql_error)?;
            state.db.query_row("SELECT body FROM pi_tree_backups WHERE project=?1 AND session_id=?2 AND sha256=?3 AND length(body)<=?4",
              params![project,session,expected.to_ascii_lowercase(),MAX_BYTES as i64], |row| row.get(0)).optional().map_err(sql_error)?
              .ok_or_else(|| EngineError::new("pi_tree_missing", "No matching backup in this project."))?
        };
        let receipt = inspect(&body, expected)?;
        if receipt.session_id != session {
            return Err(invalid());
        }
        Ok((receipt, body))
    }
}
