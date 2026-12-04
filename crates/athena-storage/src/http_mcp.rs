//! Project-scoped MCP approvals and durable operator dispatch records.
use super::{append_event, decode_error, publication, sql_error, DesktopStore, Result};
use athena_core::{EngineError, Event};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS http_mcp_registrations (
        project TEXT NOT NULL REFERENCES desktop_projects(id), id TEXT NOT NULL,
        digest TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(project,id)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS http_mcp_calls (
        project TEXT NOT NULL REFERENCES desktop_projects(id), id TEXT NOT NULL,
        server TEXT NOT NULL, pin TEXT NOT NULL, tool TEXT NOT NULL, args_digest TEXT NOT NULL,
        status TEXT NOT NULL, started_at INTEGER NOT NULL DEFAULT(unixepoch()),
        terminal_receipt TEXT, PRIMARY KEY(project,id)
    ) STRICT;";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRegistration {
    pub id: String,
    pub sha256: String,
    pub pin: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCallAudit {
    pub id: String,
    pub server: String,
    pub registration_sha256: String,
    pub tool: String,
    pub arguments_sha256: String,
    pub status: String,
    pub started_at: i64,
    pub receipt: Option<publication::Receipt>,
}

fn invalid() -> EngineError {
    EngineError::new(
        "mcp_invalid_record",
        "Invalid MCP registration or audit record.",
    )
}

fn missing() -> EngineError {
    EngineError::new(
        "mcp_registration_not_found",
        "MCP registration is unavailable in this project.",
    )
}

fn changed() -> EngineError {
    EngineError::new(
        "mcp_registration_changed",
        "Specify the exact current MCP registration digest.",
    )
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn pin_body(mut pin: Value) -> Result<(Value, String)> {
    pin.sort_all_objects();
    let body = pin.to_string();
    if body.len() > 1024 * 1024 {
        return Err(invalid());
    }
    Ok((pin, body))
}

fn registration(id: String, sha256: String, body: String) -> Result<McpRegistration> {
    if hash(body.as_bytes()) != sha256 {
        return Err(invalid());
    }
    Ok(McpRegistration {
        id,
        sha256,
        pin: serde_json::from_str(&body).map_err(decode_error)?,
    })
}

fn current_digest(db: &Connection, project: &str, id: &str) -> Result<Option<String>> {
    db.query_row(
        "SELECT digest FROM http_mcp_registrations WHERE project=?1 AND id=?2",
        params![project, id],
        |row| row.get(0),
    )
    .optional()
    .map_err(sql_error)
}

fn finish_call(
    tx: &rusqlite::Transaction<'_>,
    project: &str,
    id: &str,
    status: &str,
    bytes: &[u8],
    producer: Option<(&str, &str)>,
) -> Result<publication::Receipt> {
    if !matches!(status, "completed" | "remote_failure" | "outcome_unknown")
        || bytes.len() > publication::MAX_PUBLICATION_BYTES
        || id.len() != 36
        || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        return Err(invalid());
    }
    tx.execute_batch(publication::SCHEMA).map_err(sql_error)?;
    let name = format!("mcp-call-{id}.json");
    let receipt = publication::insert_publication(
        tx,
        project,
        &name,
        "application/json",
        producer.unzip(),
        bytes,
    )?;
    let receipt_body = serde_json::to_string(&receipt).map_err(decode_error)?;
    if tx.execute("UPDATE http_mcp_calls SET status=?3, terminal_receipt=?4 WHERE project=?1 AND id=?2 AND status='dispatch_possible'",
        params![project,id,status,receipt_body]).map_err(sql_error)? != 1 {
        return Err(invalid());
    }
    Ok(receipt)
}

fn selection_changed() -> EngineError {
    EngineError::new(
        "research_selection_changed",
        "Select the research project and conversation first.",
    )
}

fn inactive_run() -> EngineError {
    EngineError::new("inactive_run", "The conversation run has closed.")
}

impl DesktopStore {
    pub fn save_http_mcp(
        &self,
        project: &str,
        id: &str,
        pin: Value,
        previous: Option<&str>,
    ) -> Result<McpRegistration> {
        self.require_project(project)?;
        if !(1..=64).contains(&id.len())
            || !id.as_bytes()[0].is_ascii_lowercase()
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid());
        }
        let (pin, body) = pin_body(pin)?;
        let digest = hash(body.as_bytes());
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let current = current_digest(&tx, project, id)?;
        if current.as_deref() != previous && current.as_deref() != Some(&digest) {
            return Err(changed());
        }
        if current.is_none() {
            let count: i64 = tx
                .query_row(
                    "SELECT count(*) FROM http_mcp_registrations WHERE project=?1",
                    [project],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            if count >= 32 {
                return Err(EngineError::new(
                    "mcp_registration_limit",
                    "This project already has 32 MCP registrations.",
                ));
            }
        }
        tx.execute(
            "INSERT INTO http_mcp_registrations(project,id,digest,body) VALUES (?1,?2,?3,?4)
            ON CONFLICT(project,id) DO UPDATE SET digest=excluded.digest,body=excluded.body",
            params![project, id, digest, body],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(McpRegistration {
            id: id.into(),
            sha256: digest,
            pin,
        })
    }

    pub fn list_http_mcp(&self, project: &str) -> Result<Vec<McpRegistration>> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let mut statement = state
            .db
            .prepare(
                "SELECT id,digest,body FROM http_mcp_registrations WHERE project=?1 ORDER BY id",
            )
            .map_err(sql_error)?;
        let rows = statement
            .query_map([project], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(sql_error)?;
        rows.map(|row| {
            let (id, digest, body) = row.map_err(sql_error)?;
            registration(id, digest, body)
        })
        .collect()
    }

    pub fn http_mcp(&self, project: &str, id: &str, pin: &str) -> Result<McpRegistration> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let (digest, body): (String, String) = state
            .db
            .query_row(
                "SELECT digest,body FROM http_mcp_registrations WHERE project=?1 AND id=?2",
                params![project, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sql_error)?
            .ok_or_else(missing)?;
        if digest != pin {
            return Err(changed());
        }
        registration(id.into(), digest, body)
    }

    /// This row commits before a transport can send one tools/call request.
    pub fn prepare_http_mcp_call(
        &self,
        project: &str,
        id: &str,
        registration: &McpRegistration,
        tool: &str,
        args: Value,
    ) -> Result<()> {
        self.prepare_http_mcp_call_inner(project, id, registration, tool, args, None)
    }

    /// A desktop action requires the conversation still selected when dispatch becomes possible.
    pub fn prepare_chat_http_mcp_call(
        &self,
        project: &str,
        session: &str,
        run: &str,
        registration: &McpRegistration,
        tool: &str,
        args: Value,
    ) -> Result<()> {
        self.prepare_http_mcp_call_inner(
            project,
            run,
            registration,
            tool,
            args,
            Some((session, run, true)),
        )
    }

    /// Persist a model-selected dispatch before the transport sends the request.
    pub fn prepare_model_http_mcp_call(
        &self,
        project: &str,
        id: &str,
        producer: (&str, &str),
        registration: &McpRegistration,
        tool: &str,
        args: Value,
    ) -> Result<()> {
        self.prepare_http_mcp_call_inner(
            project,
            id,
            registration,
            tool,
            args,
            Some((producer.0, producer.1, false)),
        )
    }

    fn prepare_http_mcp_call_inner(
        &self,
        project: &str,
        id: &str,
        registration: &McpRegistration,
        tool: &str,
        mut args: Value,
        producer: Option<(&str, &str, bool)>,
    ) -> Result<()> {
        self.require_project(project)?;
        let (_, body) = pin_body(registration.pin.clone())?;
        if hash(body.as_bytes()) != registration.sha256 {
            return Err(changed());
        }
        args.sort_all_objects();
        let args_digest = hash(args.to_string().as_bytes());
        let mut state = self.journal().state()?;
        if let Some((session, run, _)) = producer {
            if state
                .leases
                .get(session)
                .is_none_or(|(owner, _)| owner != run)
            {
                return Err(inactive_run());
            }
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        if let Some((session, run, require_selected)) = producer {
            let active: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_sessions s JOIN runs r USING(session)
                 WHERE s.project=?1 AND s.session=?2 AND r.run=?3 AND r.state='running')",
                    params![project, session, run],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            if !active {
                return Err(inactive_run());
            }
            let selected: bool = !require_selected || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM desktop_selection s JOIN desktop_projects p ON s.project=p.id
                 WHERE s.singleton=1 AND p.id=?1 AND p.active_session=?2)",
                params![project, session], |row| row.get(0),
            ).map_err(sql_error)?;
            if !selected {
                return Err(selection_changed());
            }
        }
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        if current_digest(&tx, project, &registration.id)?.as_deref() != Some(&registration.sha256)
        {
            return Err(changed());
        }
        tx.execute("INSERT INTO http_mcp_calls(project,id,server,pin,tool,args_digest,status) VALUES (?1,?2,?3,?4,?5,?6,'dispatch_possible')",
            params![project,id,registration.id,registration.sha256,tool,args_digest]).map_err(sql_error)?;
        tx.commit().map_err(sql_error)
    }

    pub fn finish_http_mcp_call(
        &self,
        project: &str,
        id: &str,
        status: &str,
        bytes: &[u8],
    ) -> Result<publication::Receipt> {
        self.finish_mcp_audit(project, id, status, bytes, None)
    }

    pub fn finish_mcp_audit(
        &self,
        project: &str,
        id: &str,
        status: &str,
        bytes: &[u8],
        producer: Option<(&str, &str)>,
    ) -> Result<publication::Receipt> {
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let receipt = finish_call(&tx, project, id, status, bytes, producer)?;
        tx.commit().map_err(sql_error)?;
        Ok(receipt)
    }

    /// Commit the audit, its attributed publication and the conversation event together.
    pub fn finish_chat_http_mcp_call(
        &self,
        project: &str,
        session: &str,
        run: &str,
        status: &str,
        bytes: &[u8],
        outcome: std::result::Result<&str, &EngineError>,
    ) -> Result<(publication::Receipt, Event)> {
        if (status == "completed") != outcome.is_ok() {
            return Err(invalid());
        }
        let mut state = self.journal().state()?;
        if state
            .leases
            .get(session)
            .is_none_or(|(owner, _)| owner != run)
        {
            return Err(inactive_run());
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let active: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs r JOIN desktop_sessions s ON s.session=r.session
             WHERE s.project=?1 AND r.session=?2 AND r.run=?3 AND r.state='running')",
                params![project, session, run],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        if !active {
            return Err(inactive_run());
        }
        let receipt = finish_call(&tx, project, run, status, bytes, Some((session, run)))?;
        let (kind, mut payload) = match outcome {
            Ok(summary) => ("run.completed", json!({"summary":summary})),
            Err(error) => (
                if error.code == "cancelled" {
                    "run.cancelled"
                } else {
                    "run.failed"
                },
                json!({"code":error.code,"summary":error.message}),
            ),
        };
        payload["workflowReceipt"] = json!({"editions":[receipt]});
        let event = append_event(&tx, session, run, kind, &payload)?;
        tx.execute("UPDATE runs SET state=?2 WHERE run=?1", params![run, kind])
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        state.leases.remove(session);
        Ok((receipt, event))
    }

    pub fn http_mcp_audit(&self, project: &str, id: &str) -> Result<McpCallAudit> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let result = state.db.query_row(
            "SELECT server,pin,tool,args_digest,status,started_at,terminal_receipt FROM http_mcp_calls WHERE project=?1 AND id=?2",
            params![project,id], |row| {
                let receipt: Option<String> = row.get(6)?;
                Ok((McpCallAudit {
                    id:id.into(), server:row.get(0)?, registration_sha256:row.get(1)?,
                    tool:row.get(2)?, arguments_sha256:row.get(3)?, status:row.get(4)?,
                    started_at:row.get(5)?, receipt:None
                },receipt))
            }
        ).optional().map_err(sql_error)?;
        let (mut audit, receipt) = result.ok_or_else(|| {
            EngineError::new(
                "mcp_audit_not_found",
                "MCP call audit is unavailable in this project.",
            )
        })?;
        audit.receipt = receipt
            .map(|body| serde_json::from_str(&body))
            .transpose()
            .map_err(decode_error)?;
        Ok(audit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dispatch_requires_the_exact_project_pin_body_and_current_digest() {
        let files = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&files.path().join("private/mcp.sqlite"), None).unwrap();
        store.create_project("one", "First").unwrap();
        store.create_project("two", "Second").unwrap();
        let original =
            json!({"config":{"endpoint":"https://fixture.invalid/mcp"},"tools":{"tool":{}}});
        let mut pin = store
            .save_http_mcp("one", "server", original.clone(), None)
            .unwrap();
        assert_eq!(
            store
                .prepare_http_mcp_call("two", "other-project", &pin, "tool", json!({}))
                .unwrap_err()
                .code,
            "mcp_registration_changed"
        );
        pin.pin["config"]["endpoint"] = json!("https://other.invalid/mcp");
        assert_eq!(
            store
                .prepare_http_mcp_call("one", "tampered", &pin, "tool", json!({}))
                .unwrap_err()
                .code,
            "mcp_registration_changed"
        );
        let new_pin = store
            .save_http_mcp("one", "server", pin.pin.clone(), Some(&pin.sha256))
            .unwrap();
        pin.pin = original;
        assert_eq!(
            store
                .prepare_http_mcp_call("one", "stale", &pin, "tool", json!({}))
                .unwrap_err()
                .code,
            "mcp_registration_changed"
        );
        store
            .prepare_http_mcp_call("one", "fresh", &new_pin, "tool", json!({}))
            .unwrap();
        assert_eq!(
            store
                .http_mcp_audit("one", "fresh")
                .unwrap()
                .registration_sha256,
            new_pin.sha256
        );
    }
}
