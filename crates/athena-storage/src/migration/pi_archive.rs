//! Read-only display projection of a verified Pi v3 backup.

mod continuation;
pub(in crate::migration) mod redact;

pub use continuation::{PiBranchEligibility, PiContinuationReceipt};

use super::pi_tree::{id, PiTreeReceipt};
use crate::{decode_error, desktop::insert_session, sql_error, DesktopStore, Result};
use athena_core::{
    pi_archive::{
        PiArchiveBranch, PiArchiveEntry, PiArchiveMessage, PiArchivePage, PiArchiveRole,
        PiStopReason,
    },
    public_text::PublicText,
    EngineError,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MAX_BRANCHES: usize = 256;
const MAX_WALK: usize = 1_000_000;
const MAX_MESSAGES: usize = 16_384;
const MAX_DISPLAY_BYTES: usize = 32 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PiArchiveReceipt {
    pub source_session_sha256: String,
    pub source_sha256: String,
    pub branches: Vec<PiArchiveBranch>,
    pub project: String,
    pub continuation_eligibility: Vec<PiBranchEligibility>,
}

struct Node {
    key: String,
    parent: Option<usize>,
    is_tip: bool,
    message: Option<PiArchiveMessage>,
    continuation_safe: bool,
}

struct Branch {
    receipt: PiArchiveBranch,
    path: Vec<usize>,
    eligibility: PiBranchEligibility,
}

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_pi_archive",
        "The verified backup could not be projected as a Pi archive.",
    )
}

fn limit() -> EngineError {
    EngineError::new("pi_archive_limit", "The Pi tree exceeds the branch or transcript projection limits. Its private backup is still available.")
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn display_message(entry: &Value) -> Result<Option<PiArchiveMessage>> {
    let raw = &entry["message"];
    let role = match raw["role"].as_str() {
        Some("user") => PiArchiveRole::User,
        Some("assistant") => PiArchiveRole::Assistant,
        _ => return Ok(None),
    };
    if role == PiArchiveRole::Assistant
        && (raw["visibility"] == "private" || raw["channel"].as_str().is_some_and(private_channel))
    {
        return Ok(None);
    }
    let content = &raw["content"];
    let mut assistant_text = PublicText::default();
    let mut visible = String::new();
    let mut append = |text: &str| {
        if role == PiArchiveRole::Assistant {
            visible.push_str(&assistant_text.push(text));
        } else {
            visible.push_str(text);
        }
    };
    if let Some(text) = content.as_str() {
        append(text);
    } else if let Some(parts) = content.as_array() {
        for part in parts {
            if part["type"] == "text"
                && part["visibility"] != "private"
                && !part["channel"].as_str().is_some_and(private_channel)
            {
                if let Some(text) = part["text"].as_str() {
                    append(text);
                }
            }
        }
    }
    let visible = redact::redact_credentials(&visible);
    if visible.len() > MAX_MESSAGE_BYTES {
        return Err(limit());
    }
    let stop_reason = if role == PiArchiveRole::Assistant {
        match raw["stopReason"].as_str() {
            Some("pending") => Some(PiStopReason::Pending),
            Some("deferred") => Some(PiStopReason::Deferred),
            Some("stop") => Some(PiStopReason::Stop),
            Some("length") => Some(PiStopReason::Length),
            Some("toolUse") => Some(PiStopReason::ToolUse),
            Some("error") => Some(PiStopReason::Error),
            Some("aborted") => Some(PiStopReason::Aborted),
            _ => None,
        }
    } else {
        None
    };
    if visible.is_empty()
        && !matches!(
            stop_reason,
            Some(
                PiStopReason::Pending
                    | PiStopReason::Error
                    | PiStopReason::Aborted
                    | PiStopReason::Deferred
            )
        )
    {
        return Ok(None);
    }
    Ok(Some(PiArchiveMessage {
        role,
        text: visible,
        timestamp: entry["timestamp"]
            .as_str()
            .filter(|value| valid_timestamp(value))
            .map(str::to_owned),
        stop_reason,
    }))
}

/// Pi writes UTC ISO 8601 timestamps. Copy only that shape rather than arbitrary metadata.
fn valid_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 24
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'.',
            23 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}

fn private_channel(value: &str) -> bool {
    matches!(value, "analysis" | "thinking" | "reasoning" | "private")
}

fn tree(bytes: &[u8]) -> Result<Vec<Node>> {
    let mut by_id = HashMap::new();
    let mut nodes: Vec<Node> = Vec::new();
    for line in std::str::from_utf8(bytes)
        .map_err(|_| invalid())?
        .lines()
        .skip(1)
    {
        let entry: Value = serde_json::from_str(line).map_err(|_| invalid())?;
        let parent = entry["parentId"]
            .as_str()
            .map(|id| by_id.get(id).copied().ok_or_else(invalid))
            .transpose()?;
        if let Some(index) = parent {
            let node: &mut Node = nodes.get_mut(index).ok_or_else(invalid)?;
            node.is_tip = false;
        }
        let key = id(&entry)?.to_owned();
        by_id.insert(key.clone(), nodes.len());
        let message = if entry["type"] == "message" {
            display_message(&entry)?
        } else {
            None
        };
        nodes.push(Node {
            key,
            parent,
            is_tip: true,
            continuation_safe: continuation::safe_entry(&entry, message.as_ref()),
            message,
        });
    }
    Ok(nodes)
}

fn project_branches(project: &str, source: &PiTreeReceipt, nodes: &[Node]) -> Result<Vec<Branch>> {
    let mut branches = Vec::new();
    let mut walks = 0;
    let mut messages = 0;
    let mut bytes = 0;
    for (index, tip) in nodes.iter().enumerate().filter(|(_, node)| node.is_tip) {
        if branches.len() == MAX_BRANCHES {
            return Err(limit());
        }
        let ordinal = branches.len() + 1;
        let path_key = json!([project, source.session_id, source.sha256, tip.key]);
        let session_id = format!("pi-archive-{}", hash(path_key.to_string().as_bytes()));
        let mut path = Vec::new();
        let mut unsupported_entries = 0;
        let mut at = Some(index);
        while let Some(index) = at {
            walks += 1;
            if walks > MAX_WALK {
                return Err(limit());
            }
            let node = &nodes[index];
            unsupported_entries += usize::from(!node.continuation_safe);
            if let Some(message) = &node.message {
                messages += 1;
                bytes += message.text.len();
                if messages > MAX_MESSAGES || bytes > MAX_DISPLAY_BYTES {
                    return Err(limit());
                }
                path.push(index);
            }
            at = node.parent;
        }
        path.reverse();
        let eligibility =
            PiBranchEligibility::from_path(&session_id, &path, nodes, unsupported_entries)?;
        let receipt = PiArchiveBranch {
            session_id,
            ordinal,
            messages: path.len(),
            leaf_sha256: hash(tip.key.as_bytes()),
        };
        branches.push(Branch {
            receipt,
            path,
            eligibility,
        });
    }
    Ok(branches)
}

fn add_entries(tx: &Transaction<'_>, branch: &Branch, nodes: &[Node]) -> Result<()> {
    let mut insert = tx
        .prepare(
            "INSERT INTO pi_archive_entries(session,seq,source_entry_sha256,message)
        VALUES(?1,?2,?3,?4)",
        )
        .map_err(sql_error)?;
    for (index, node) in branch.path.iter().map(|index| &nodes[*index]).enumerate() {
        let message = node.message.as_ref().ok_or_else(invalid)?;
        insert
            .execute(params![
                branch.receipt.session_id,
                (index + 1) as i64,
                hash(node.key.as_bytes()),
                serde_json::to_string(message).map_err(decode_error)?,
            ])
            .map_err(sql_error)?;
    }
    Ok(())
}

fn checked_ordinal(value: i64) -> rusqlite::Result<usize> {
    usize::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn branch_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PiArchiveBranch> {
    Ok(PiArchiveBranch {
        session_id: row.get(0)?,
        ordinal: checked_ordinal(row.get(1)?)?,
        leaf_sha256: row.get(2)?,
        messages: checked_ordinal(row.get(3)?)?,
    })
}

pub(super) fn check_projection(source: &PiTreeReceipt, bytes: &[u8]) -> Result<usize> {
    Ok(project_branches("", source, &tree(bytes)?)?.len())
}

pub(super) fn import_projection(
    tx: &Transaction<'_>,
    project: &str,
    source_session: &str,
    source: &PiTreeReceipt,
    bytes: &[u8],
) -> Result<PiArchiveReceipt> {
    let nodes = tree(bytes)?;
    let branches = project_branches(project, source, &nodes)?;
    for branch in &branches {
        let info = &branch.receipt;
        let saved = tx
            .query_row(
                "SELECT session,ordinal,leaf_sha256,messages FROM pi_archive_branches
                WHERE project=?1 AND source_session=?2 AND source_sha256=?3 AND ordinal=?4",
                params![project, source_session, source.sha256, info.ordinal as i64],
                branch_row,
            )
            .optional()
            .map_err(sql_error)?;
        if let Some(saved) = saved {
            if saved != *info {
                return Err(invalid());
            }
            continue;
        }
        insert_session(
            tx,
            project,
            &info.session_id,
            &format!("Pi archive · branch {}", info.ordinal),
        )?;
        tx.execute("INSERT INTO pi_archive_branches(session,project,source_session,source_sha256,leaf_sha256,ordinal,messages)
                VALUES(?1,?2,?3,?4,?5,?6,?7)", params![info.session_id,project,source_session,source.sha256,info.leaf_sha256,info.ordinal as i64,info.messages as i64]).map_err(sql_error)?;
        add_entries(tx, branch, &nodes)?;
    }
    Ok(PiArchiveReceipt {
        source_session_sha256: hash(source_session.as_bytes()),
        source_sha256: source.sha256.clone(),
        project: project.to_owned(),
        continuation_eligibility: branches
            .iter()
            .map(|branch| branch.eligibility.clone())
            .collect(),
        branches: branches.into_iter().map(|branch| branch.receipt).collect(),
    })
}

impl DesktopStore {
    /// Build a visible archive from an exact private backup without creating native model runs.
    pub fn import_pi_archive(
        &self,
        project: &str,
        source_session: &str,
        sha256: &str,
    ) -> Result<PiArchiveReceipt> {
        let (source, bytes) = self.verified_pi_tree(project, source_session, sha256)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let mut receipt = import_projection(&tx, project, source_session, &source, &bytes)?;
        receipt.source_session_sha256 = hash(source.session_id.as_bytes());
        tx.commit().map_err(sql_error)?;
        Ok(receipt)
    }

    pub fn read_pi_archive(
        &self,
        project: &str,
        session: &str,
        after: u64,
        limit: usize,
    ) -> Result<PiArchivePage> {
        self.replay_pi_archive(project, session, after, None, limit)?
            .ok_or_else(|| {
                EngineError::new(
                    "pi_archive_not_found",
                    "Pi archive is unavailable in this project.",
                )
            })
    }

    /// Return an immutable archive page, or None for an ordinary conversation in this project.
    pub fn replay_pi_archive(
        &self,
        project: &str,
        session: &str,
        after: u64,
        through: Option<u64>,
        limit: usize,
    ) -> Result<Option<PiArchivePage>> {
        self.require_session(project, session)?;
        if !session.starts_with("pi-archive-") {
            return Ok(None);
        }
        if !(1..=256).contains(&limit) {
            return Err(EngineError::new(
                "invalid_page_size",
                "Archive pages contain between 1 and 256 entries.",
            ));
        }
        let state = self.journal().state()?;
        let archive = state
            .db
            .query_row(
                "SELECT session,ordinal,leaf_sha256,messages,source_session,source_sha256
            FROM pi_archive_branches WHERE project=?1 AND session=?2",
                params![project, session],
                |row| {
                    Ok((
                        branch_row(row)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(sql_error)?;
        let Some((branch, source_session, source_sha256)) = archive else {
            return Ok(None);
        };
        let high_water = branch.messages as u64;
        if after > high_water || through.is_some_and(|through| through != high_water) {
            return Err(EngineError::new(
                "invalid_cursor",
                "Replay cursor is outside the Pi archive.",
            ));
        }
        let entries = replay(&state.db, session, after as i64, limit as i64)?;
        let count = (high_water - after).min(limit as u64) as usize;
        if entries.len() != count
            || entries
                .iter()
                .enumerate()
                .any(|(i, entry)| entry.seq != after + i as u64 + 1)
        {
            return Err(EngineError::new(
                "replay_gap",
                "Pi archive is missing a recorded entry.",
            ));
        }
        Ok(Some(PiArchivePage {
            read_only: true,
            source_session_sha256: hash(source_session.as_bytes()),
            source_sha256,
            branch,
            high_water,
            entries,
        }))
    }
}

fn exists(db: &Connection, session: &str) -> Result<bool> {
    if !session.starts_with("pi-archive-") {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pi_archive_branches WHERE session=?1)",
        [session],
        |row| row.get(0),
    )
    .map_err(sql_error)
}

pub(crate) fn require_journal(db: &Connection, session: &str) -> Result<()> {
    if exists(db, session)? {
        return Err(EngineError::new(
            "pi_archive_scope_required",
            "Use the project-scoped Pi archive reader for this conversation.",
        ));
    }
    Ok(())
}

pub(crate) fn require_writable(db: &Connection, session: &str) -> Result<()> {
    if exists(db, session)? {
        return Err(EngineError::new(
            "pi_archive_read_only",
            "Imported Pi archives are read-only conversations.",
        ));
    }
    Ok(())
}

fn replay(db: &Connection, session: &str, after: i64, limit: i64) -> Result<Vec<PiArchiveEntry>> {
    let mut statement = db
        .prepare(
            "SELECT seq,source_entry_sha256,message FROM pi_archive_entries
            WHERE session=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )
        .map_err(sql_error)?;
    let rows = statement
        .query_map(params![session, after, limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get(1)?, row.get::<_, String>(2)?))
        })
        .map_err(sql_error)?;
    rows.map(|row| {
        let (seq, source_entry_sha256, message) = row.map_err(sql_error)?;
        Ok(PiArchiveEntry {
            seq: u64::try_from(seq).map_err(|_| invalid())?,
            source_entry_sha256,
            message: serde_json::from_str(&message).map_err(decode_error)?,
        })
    })
    .collect()
}
