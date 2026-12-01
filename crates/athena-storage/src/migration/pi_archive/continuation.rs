//! Opt-in continuation of a complete, public text conversation; preserve the archived source.
use super::{hash, invalid, project_branches, tree, Node};
use crate::{decode_error, desktop::insert_session, sql_error, DesktopStore, Result, Store};
use athena_core::{
    pi_archive::{PiArchiveMessage, PiArchiveRole, PiStopReason},
    EngineError, Message, Role, TEAM_CHIEF_CONTEXT_BYTES,
};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;

// Leave room for the instructions and initial prompt in the smallest supported chief turn.
const HISTORY_LIMIT: usize = TEAM_CHIEF_CONTEXT_BYTES - 16 * 1024;

fn native_message(display: &PiArchiveMessage) -> Message {
    let role = match display.role {
        PiArchiveRole::User => Role::User,
        PiArchiveRole::Assistant => Role::Assistant,
    };
    Message::text(role, &display.text)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PiBranchEligibility {
    pub archive_session: String,
    pub supported: bool,
    pub unsupported_entries: usize,
    pub complete_dialogue: bool,
    pub encoded_history_bytes: usize,
    pub max_history_bytes: usize,
}

impl PiBranchEligibility {
    pub(super) fn from_path(
        session: &str,
        path: &[usize],
        nodes: &[Node],
        unsupported: usize,
    ) -> Result<Self> {
        let complete = !path.is_empty()
            && path.len().is_multiple_of(2)
            && path.iter().enumerate().all(|(index, node)| {
                let expected = if index.is_multiple_of(2) {
                    PiArchiveRole::User
                } else {
                    PiArchiveRole::Assistant
                };
                nodes[*node]
                    .message
                    .as_ref()
                    .is_some_and(|message| message.role == expected)
            });
        // Include JSON escaping, role envelopes, commas and array brackets, as the runtime does.
        let mut bytes = 2 + path.len().saturating_sub(1);
        for index in path {
            let display = nodes[*index].message.as_ref().ok_or_else(invalid)?;
            bytes += serde_json::to_vec(&native_message(display))
                .map_err(decode_error)?
                .len();
        }
        Ok(Self {
            archive_session: session.to_owned(),
            supported: unsupported == 0 && complete && bytes <= HISTORY_LIMIT,
            unsupported_entries: unsupported,
            complete_dialogue: complete,
            encoded_history_bytes: bytes,
            max_history_bytes: HISTORY_LIMIT,
        })
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PiContinuationReceipt {
    pub project: String,
    pub archive_session: String,
    pub session: String,
    pub source_sha256: String,
    pub leaf_sha256: String,
    pub messages: usize,
}

// Reject history that would change meaning if a file, a tool call, private
// reasoning, a resume token or an unfinished response were discarded.
pub(super) fn safe_entry(entry: &Value, display: Option<&PiArchiveMessage>) -> bool {
    match entry["type"].as_str() {
        Some("model_change" | "thinking_level_change") => return true, // historical selection only
        Some("message") => (),
        _ => return false,
    }
    let envelope = ["type", "id", "parentId", "timestamp", "message"];
    if !entry
        .as_object()
        .is_some_and(|object| object.keys().all(|key| envelope.contains(&key.as_str())))
    {
        return false;
    }
    let Some(display) = display else { return false };
    let Some(raw) = entry["message"].as_object() else {
        return false;
    };
    let known_fields = [
        "role",
        "content",
        "timestamp",
        "api",
        "provider",
        "model",
        "usage",
        "stopReason",
        "id",
        "responseId",
    ];
    if raw.keys().any(|key| !known_fields.contains(&key.as_str())) || display.text.trim().is_empty()
    {
        return false;
    }
    if display.role == PiArchiveRole::Assistant && display.stop_reason != Some(PiStopReason::Stop) {
        return false;
    }
    let Some(content) = raw.get("content") else {
        return false;
    };
    if let Some(text) = content.as_str() {
        return text == display.text;
    }
    let Some(parts) = content.as_array() else {
        return false;
    };
    // Verify that the archive projection neither removed nor redacted any text.
    let mut remaining = display.text.as_str();
    for part in parts {
        let Some(obj) = part.as_object() else {
            return false;
        };
        if obj.len() != 2 || part["type"] != "text" {
            return false;
        }
        let Some(tail) = part["text"]
            .as_str()
            .and_then(|text| remaining.strip_prefix(text))
        else {
            return false;
        };
        remaining = tail;
    }
    remaining.is_empty()
}

fn missing() -> EngineError {
    EngineError::new(
        "pi_archive_not_found",
        "The pinned Pi archive is unavailable in this project.",
    )
}

impl Store {
    /// Older databases may already contain a fork larger than this entry point accepts.
    /// Refuse an impossible first turn before a failed run can prevent guarded undo.
    pub fn preflight_pi_continuation(
        &self,
        session: &str,
        prompt: &str,
        limit: usize,
    ) -> Result<()> {
        let bytes: Option<i64> = self.state()?.db.query_row(
            "SELECT (SELECT SUM(octet_length(body) + 1) FROM pi_continuation_messages WHERE session=?1)
             FROM pi_continuations WHERE session=?1 AND NOT EXISTS(SELECT 1 FROM runs WHERE session=?1)",
            [session], |row| row.get(0),
        ).optional().map_err(sql_error)?;
        if let Some(bytes) = bytes {
            let user_bytes = serde_json::to_vec(&Message::text(Role::User, prompt))
                .map_err(decode_error)?
                .len();
            if usize::try_from(bytes)
                .unwrap_or(usize::MAX)
                .saturating_add(user_bytes + 2)
                > limit
            {
                return Err(EngineError::new("context_limit", "The imported dialogue and this prompt exceed the run context limit. The unused fork can still be undone."));
            }
        }
        Ok(())
    }
}

impl DesktopStore {
    /// Store public dialogue as imported context. No synthetic run or event is admitted.
    pub fn continue_pi_archive(
        &self,
        project: &str,
        archive: &str,
        sha256: &str,
    ) -> Result<PiContinuationReceipt> {
        self.require_session(project, archive)?;
        let source: String = self.journal().state()?.db.query_row(
            "SELECT source_session FROM pi_archive_branches WHERE project=?1 AND session=?2 AND source_sha256=lower(?3)",
            params![project,archive,sha256], |r| r.get(0)
        ).optional().map_err(sql_error)?.ok_or_else(missing)?;
        let (tree_info, bytes) = self.verified_pi_tree(project, &source, sha256)?;
        let nodes = tree(&bytes)?;
        let branch = project_branches(project, &tree_info, &nodes)?
            .into_iter()
            .find(|b| b.receipt.session_id == archive)
            .ok_or_else(invalid)?;
        let session = format!("pi-continued-{}", hash(archive.as_bytes()));
        let receipt = PiContinuationReceipt {
            project: project.to_owned(),
            archive_session: archive.to_owned(),
            session: session.clone(),
            source_sha256: tree_info.sha256,
            leaf_sha256: branch.receipt.leaf_sha256,
            messages: branch.path.len(),
        };
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let existing: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM pi_continuations WHERE project=?1 AND session=?2 AND archive=?3 AND source_sha256=?4)",params![project,session,archive,receipt.source_sha256],|r|r.get(0)).map_err(sql_error)?;
        if existing {
            return Ok(receipt);
        }
        if branch.eligibility.encoded_history_bytes > HISTORY_LIMIT {
            return Err(EngineError::new("pi_continuation_context_limit", "The encoded history exceeds the native continuation budget. Open the read-only branch to review the full dialogue."));
        }
        if !branch.eligibility.supported {
            return Err(EngineError::new("pi_continuation_unsupported", "Only complete public text exchanges may become native context. The original tree remains in the private archive."));
        }
        insert_session(
            &tx,
            project,
            &session,
            &format!("Continued Pi archive · branch {}", branch.receipt.ordinal),
        )?;
        tx.execute("INSERT INTO pi_continuations(session,project,archive,source_sha256) VALUES(?1,?2,?3,?4)",
            params![session, project, archive, receipt.source_sha256]).map_err(sql_error)?;
        {
            let mut add = tx.prepare("INSERT INTO pi_continuation_messages(session,seq,source_entry_sha256,body) VALUES(?1,?2,?3,?4)").map_err(sql_error)?;
            for (i, index) in branch.path.iter().enumerate() {
                let node = &nodes[*index];
                let display = node.message.as_ref().ok_or_else(invalid)?;
                let msg = native_message(display);
                add.execute(params![
                    session,
                    (i + 1) as i64,
                    hash(node.key.as_bytes()),
                    serde_json::to_string(&msg).map_err(decode_error)?
                ])
                .map_err(sql_error)?;
            }
        }
        tx.commit().map_err(sql_error)?;
        Ok(receipt)
    }

    /// Undo only the exact, unused fork. Never remove a subsequent run or delegated task.
    pub fn undo_pi_continuation(&self, project: &str, session: &str, sha256: &str) -> Result<()> {
        self.require_session(project, session)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let pinned: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM pi_continuations WHERE project=?1 AND session=?2 AND source_sha256=lower(?3))",
            params![project,session,sha256], |r|r.get(0)).map_err(sql_error)?;
        if !pinned {
            return Err(missing());
        }
        let in_use: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session=?1)
             OR EXISTS(SELECT 1 FROM bot_deliveries WHERE session=?1)
             OR EXISTS(SELECT 1 FROM desktop_projects WHERE active_session=?1)",
                [session],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if in_use {
            return Err(EngineError::new("pi_continuation_in_use","The fork is selected or already has native activity. Preserve it alongside the original archive."));
        }
        tx.execute("DELETE FROM pi_continuations WHERE session=?1", [session])
            .map_err(sql_error)?;
        tx.execute("DELETE FROM desktop_sessions WHERE session=?1", [session])
            .map_err(sql_error)?;
        tx.execute("DELETE FROM sessions WHERE session=?1", [session])
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)
    }
}
