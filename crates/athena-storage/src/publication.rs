//! Immutable project editions. Payload and receipt are committed together.
use crate::{append_event, sql_error, DesktopStore, Result};
pub use athena_core::engineering::Receipt;
use athena_core::{EngineError, Event};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub(super) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS native_publications (
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    name TEXT NOT NULL, version INTEGER NOT NULL CHECK(version>0),
    media_type TEXT NOT NULL, session TEXT, run TEXT REFERENCES runs(run),
    digest TEXT NOT NULL, bytes BLOB NOT NULL, created_at INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY(project,name,version), FOREIGN KEY(project,session) REFERENCES desktop_sessions(project,session),
    CHECK((session IS NULL) = (run IS NULL))
) STRICT";
pub const MAX_PUBLICATION_BYTES: usize = 8 * 1024 * 1024;
const PUBLICATION_PAGE: usize = 32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PublicationCursor {
    pub name: String,
    pub version: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationPage {
    pub editions: Vec<Receipt>,
    pub next_after: Option<PublicationCursor>,
}

/// A named immutable publication created by a trusted host.
pub struct Publication<'a> {
    pub name: &'a str,
    pub media_type: &'a str,
    pub bytes: &'a [u8],
}

fn invalid() -> EngineError {
    EngineError::new(
        "invalid_publication",
        "Expected a bounded artifact with a simple name and a media type.",
    )
}

pub(super) fn validate(edition: &Publication<'_>) -> Result<()> {
    let &Publication {
        name,
        media_type,
        bytes,
    } = edition;
    if name.is_empty()
        || name.len() > 180
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || !matches!(
            media_type,
            "application/json"
                | "application/x-athena-bundle"
                | "application/x-extension-fcstd"
                | "model/step"
                | "model/stl"
                | "application/x-gmsh"
                | "application/vnd.vtk"
                | "application/x-nifti"
                | "application/x-kicad-pcb"
                | "application/x-kicad-schematic"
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
    Ok(())
}

impl DesktopStore {
    /// Publish a local tool result and journal its receipt in the same active run.
    pub fn publish_run_tool_result(
        &self,
        project: &str,
        (session, run): (&str, &str),
        edition: Publication<'_>,
        tool: &str,
        mut result: Map<String, Value>,
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<(Receipt, Event)> {
        validate(&edition)?;
        let inactive = || EngineError::new("inactive_run", "The conversation run has closed.");
        let mut state = self.journal().state()?;
        if !state
            .leases
            .get(session)
            .is_some_and(|(owner, _)| owner == run)
        {
            return Err(inactive());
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
            return Err(inactive());
        }
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let receipt = insert_publication(
            &tx,
            project,
            edition.name,
            edition.media_type,
            (Some(session), Some(run)),
            edition.bytes,
        )?;
        result.insert("receipt".to_owned(), json!(receipt));
        let event = append_event(
            &tx,
            session,
            run,
            "tool.completed",
            &json!({"round":1,"id":tool,"name":tool,"result":result}),
        )?;
        before_commit()?;
        tx.commit().map_err(sql_error)?;
        Ok((receipt, event))
    }

    /// Returns exact edition receipts without allocating their published bytes.
    pub fn publications_page(
        &self,
        project: &str,
        after: Option<&PublicationCursor>,
    ) -> Result<PublicationPage> {
        self.require_project(project)?;
        let (name, version) = match after {
            Some(cursor)
                if !cursor.name.is_empty() && cursor.name.len() <= 180 && cursor.version > 0 =>
            {
                (
                    cursor.name.as_str(),
                    i64::try_from(cursor.version).map_err(|_| invalid())?,
                )
            }
            Some(_) => return Err(invalid()),
            None => ("", 0),
        };
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let mut query = state
            .db
            .prepare(
                "SELECT name,version,media_type,session,run,digest,length(bytes)
             FROM native_publications WHERE project=?1 AND (name,version)>(?2,?3)
             ORDER BY name,version LIMIT ?4",
            )
            .map_err(sql_error)?;
        let mut editions = query
            .query_map(
                params![project, name, version, PUBLICATION_PAGE as i64 + 1],
                |row| {
                    Ok(Receipt {
                        project: project.into(),
                        name: row.get(0)?,
                        version: row
                            .get::<_, i64>(1)?
                            .try_into()
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        media_type: row.get(2)?,
                        session: row.get(3)?,
                        run: row.get(4)?,
                        sha256: row.get(5)?,
                        size: row
                            .get::<_, i64>(6)?
                            .try_into()
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    })
                },
            )
            .map_err(sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sql_error)?;
        let next_after = if editions.len() > PUBLICATION_PAGE {
            editions.pop();
            editions.last().map(|edition| PublicationCursor {
                name: edition.name.clone(),
                version: edition.version,
            })
        } else {
            None
        };
        Ok(PublicationPage {
            editions,
            next_after,
        })
    }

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
        let mut receipts = self.publish_bundle(
            project,
            producer,
            &[Publication {
                name,
                media_type,
                bytes,
            }],
        )?;
        Ok(receipts.remove(0))
    }

    /// Commit related editions together so a failed artifact leaves no partial result.
    pub fn publish_bundle(
        &self,
        project: &str,
        producer: Option<(&str, &str)>,
        editions: &[Publication<'_>],
    ) -> Result<Vec<Receipt>> {
        self.publish_bundle_checked(project, producer, editions, || Ok(()))
    }

    /// Check the caller's cancellation/deadline inside the write transaction.
    /// This callback must not access the store.
    pub fn publish_bundle_checked(
        &self,
        project: &str,
        producer: Option<(&str, &str)>,
        editions: &[Publication<'_>],
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<Vec<Receipt>> {
        self.publish_transaction(project, producer, editions, |_, _| before_commit())
    }

    /// Seal an archive using the exact editions it will be committed with.
    /// The seal and cancellation callbacks must not access the store.
    pub fn publish_sealed_bundle(
        &self,
        project: &str,
        editions: &[Publication<'_>],
        archive_name: &str,
        seal: impl FnOnce(&[Receipt]) -> Result<Vec<u8>>,
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<Vec<Receipt>> {
        if editions.len() >= 32 {
            return Err(invalid());
        }
        let mut names = std::collections::BTreeSet::from([archive_name]);
        if editions.iter().any(|edition| !names.insert(edition.name)) {
            return Err(invalid());
        }
        self.publish_transaction(project, None, editions, |tx, receipts| {
            let bytes = seal(receipts)?;
            let archive = Publication {
                name: archive_name,
                media_type: "application/x-athena-bundle",
                bytes: &bytes,
            };
            validate(&archive)?;
            receipts.push(insert_publication(
                tx,
                project,
                archive.name,
                archive.media_type,
                (None, None),
                archive.bytes,
            )?);
            before_commit()
        })
    }

    fn publish_transaction(
        &self,
        project: &str,
        producer: Option<(&str, &str)>,
        editions: &[Publication<'_>],
        before_commit: impl FnOnce(&rusqlite::Connection, &mut Vec<Receipt>) -> Result<()>,
    ) -> Result<Vec<Receipt>> {
        if !(1..=32).contains(&editions.len()) {
            return Err(invalid());
        }
        for edition in editions {
            validate(edition)?;
        }
        self.require_project(project)?;
        let (session, run) = producer.unzip();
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
        let mut receipts = Vec::with_capacity(editions.len());
        for &Publication {
            name,
            media_type,
            bytes,
        } in editions
        {
            receipts.push(insert_publication(
                &tx,
                project,
                name,
                media_type,
                (session, run),
                bytes,
            )?);
        }
        before_commit(&tx, &mut receipts)?;
        tx.commit().map_err(sql_error)?;
        Ok(receipts)
    }

    /// Commit an initial host edition only if neither name exists in the project.
    /// The absence checks and insertion share an immediate write transaction.
    pub fn publish_initial_unless(
        &self,
        project: &str,
        edition: Publication<'_>,
        blocker: &str,
    ) -> Result<bool> {
        validate(&edition)?;
        self.require_project(project)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let changed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM native_publications WHERE project=?1 AND name IN (?2,?3))",
            params![project, edition.name, blocker],
            |row| row.get(0),
        ).map_err(sql_error)?;
        if changed {
            return Ok(false);
        }
        insert_publication(
            &tx,
            project,
            edition.name,
            edition.media_type,
            (None, None),
            edition.bytes,
        )?;
        tx.commit().map_err(sql_error)?;
        Ok(true)
    }

    pub fn publication(
        &self,
        project: &str,
        name: &str,
        version: u64,
    ) -> Result<(Receipt, Vec<u8>)> {
        self.read_publication(project, name, Some(version))?
            .ok_or_else(|| {
                EngineError::new(
                    "publication_not_found",
                    "Publication is unavailable in this project.",
                )
            })
    }

    /// Read the newest edition and verify its digest, or report that it has no editions.
    pub fn latest_publication(
        &self,
        project: &str,
        name: &str,
    ) -> Result<Option<(Receipt, Vec<u8>)>> {
        self.read_publication(project, name, None)
    }

    /// Commit only when the latest edition equals `expected` (zero means absent).
    pub fn publish_if_latest(
        &self,
        project: &str,
        edition: Publication<'_>,
        expected: u64,
    ) -> Result<Option<Receipt>> {
        validate(&edition)?;
        self.require_project(project)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        let current: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version),0) FROM native_publications WHERE project=?1 AND name=?2",
            params![project, edition.name],
            |row| row.get(0),
        ).map_err(sql_error)?;
        if u64::try_from(current).ok() != Some(expected) {
            return Ok(None);
        }
        let receipt = insert_publication(
            &tx,
            project,
            edition.name,
            edition.media_type,
            (None, None),
            edition.bytes,
        )?;
        tx.commit().map_err(sql_error)?;
        Ok(Some(receipt))
    }

    fn read_publication(
        &self,
        project: &str,
        name: &str,
        version: Option<u64>,
    ) -> Result<Option<(Receipt, Vec<u8>)>> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        let version = version
            .map(i64::try_from)
            .transpose()
            .map_err(|_| invalid())?;
        let record = state.db.query_row(
            "SELECT version,media_type,session,run,digest,length(bytes),CASE WHEN length(bytes)<=?4 THEN bytes END
             FROM native_publications WHERE project=?1 AND name=?2 AND version=COALESCE(?3,(
                 SELECT MAX(version) FROM native_publications WHERE project=?1 AND name=?2
             ))",
            params![project, name, version, MAX_PUBLICATION_BYTES as i64],
            |r| {
                let receipt = Receipt {
                    project: project.into(),
                    name: name.into(),
                    version: r.get::<_, i64>(0)?.try_into().map_err(|_| rusqlite::Error::InvalidQuery)?,
                    media_type: r.get(1)?,
                    session: r.get(2)?,
                    run: r.get(3)?,
                    sha256: r.get(4)?,
                    size: r.get::<_, i64>(5)?.try_into().map_err(|_| rusqlite::Error::InvalidQuery)?,
                };
                Ok((receipt, r.get::<_, Option<Vec<u8>>>(6)?))
            },
        ).optional().map_err(sql_error)?;
        let Some((receipt, bytes)) = record else {
            return Ok(None);
        };
        let Some(bytes) =
            bytes.filter(|bytes| format!("{:x}", Sha256::digest(bytes)) == receipt.sha256)
        else {
            return Err(EngineError::new(
                "integrity_error",
                "Published bytes failed their recorded digest.",
            ));
        };
        Ok(Some((receipt, bytes)))
    }
}

pub(super) fn insert_publication(
    db: &rusqlite::Connection,
    project: &str,
    name: &str,
    media_type: &str,
    producer: (Option<&str>, Option<&str>),
    bytes: &[u8],
) -> Result<Receipt> {
    let (session, run) = producer;
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    let version:i64 = db.query_row("INSERT INTO native_publications(project,name,version,media_type,session,run,digest,bytes) SELECT ?1,?2,COALESCE(MAX(version),0)+1,?3,?4,?5,?6,?7 FROM native_publications WHERE project=?1 AND name=?2 RETURNING version",
        params![project,name,media_type,session,run,sha256,bytes],|r|r.get(0)).map_err(sql_error)?;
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

const ATTACHMENTS: &str = "CREATE TABLE IF NOT EXISTS native_chat_attachments (
    project TEXT NOT NULL, session TEXT NOT NULL, name TEXT NOT NULL, version INTEGER NOT NULL,
    PRIMARY KEY(project, name, version),
    FOREIGN KEY(project, session) REFERENCES desktop_sessions(project, session),
    FOREIGN KEY(project, name, version) REFERENCES native_publications(project, name, version)
) STRICT";

impl DesktopStore {
    /// Bind the selected input edition to the conversation that imported it.
    pub fn publish_chat_attachment(
        &self,
        project: &str,
        session: &str,
        edition: Publication<'_>,
    ) -> Result<Receipt> {
        validate(&edition)?;
        self.require_writable_session(project, session)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(SCHEMA).map_err(sql_error)?;
        tx.execute_batch(ATTACHMENTS).map_err(sql_error)?;
        let receipt = insert_publication(
            &tx,
            project,
            edition.name,
            edition.media_type,
            (None, None),
            edition.bytes,
        )?;
        tx.execute(
            "INSERT INTO native_chat_attachments VALUES(?1,?2,?3,?4)",
            params![project, session, receipt.name, receipt.version as i64],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(receipt)
    }

    /// Obtain the receipt for approval without loading the input bytes.
    pub fn chat_attachment_receipt(
        &self,
        project: &str,
        session: &str,
        name: &str,
        version: u64,
        sha256: &str,
    ) -> Result<Receipt> {
        let state = self.journal().state()?;
        state.db.execute_batch(SCHEMA).map_err(sql_error)?;
        state.db.execute_batch(ATTACHMENTS).map_err(sql_error)?;
        state
            .db
            .query_row(
                "SELECT p.media_type, length(p.bytes) FROM native_chat_attachments a
             JOIN native_publications p USING(project,name,version)
             WHERE a.project=?1 AND a.session=?2 AND a.name=?3 AND a.version=?4 AND p.digest=?5",
                params![
                    project,
                    session,
                    name,
                    i64::try_from(version).map_err(|_| invalid())?,
                    sha256
                ],
                |r| {
                    Ok(Receipt {
                        project: project.into(),
                        name: name.into(),
                        version,
                        media_type: r.get(0)?,
                        session: None,
                        run: None,
                        sha256: sha256.into(),
                        size: r.get::<_, i64>(1)? as usize,
                    })
                },
            )
            .optional()
            .map_err(sql_error)?
            .ok_or_else(|| {
                EngineError::new(
                    "invalid_attachment",
                    "Attach the file in this conversation to use its verified edition.",
                )
            })
    }
}

impl crate::Store {
    /// Verify the active chief lease and record a tool's start before invoking it.
    pub fn record_run_tool_started(
        &self,
        project: &str,
        (session, run): (&str, &str),
        payload: &Value,
    ) -> Result<Event> {
        self.persist(session, run, &[], "tool.started", payload, |tx| {
            require_chief_tool_run(tx, project, session, run)?;
            Ok(None)
        })
    }

    /// Commit editions and their tool receipt while leaving the chief run active.
    pub fn publish_run_tool_completed(
        &self,
        project: &str,
        producer: (&str, &str),
        payload: &Value,
        editions: &[Publication<'_>],
        check_active: impl FnOnce() -> Result<()>,
    ) -> Result<Event> {
        self.persist_publications(
            project,
            producer,
            &[],
            "tool.completed",
            payload,
            editions,
            check_active,
        )
    }

    /// Commit the result and all native tool artifacts in the run's terminal transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_with_publications(
        &self,
        project: &str,
        session: &str,
        run: &str,
        messages: &[athena_core::Message],
        payload: &serde_json::Value,
        editions: &[Publication<'_>],
        check_active: impl FnOnce() -> Result<()>,
    ) -> Result<athena_core::Event> {
        self.persist_publications(
            project,
            (session, run),
            messages,
            "run.completed",
            payload,
            editions,
            check_active,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_publications(
        &self,
        project: &str,
        (session, run): (&str, &str),
        messages: &[athena_core::Message],
        kind: &str,
        payload: &Value,
        editions: &[Publication<'_>],
        check_active: impl FnOnce() -> Result<()>,
    ) -> Result<Event> {
        if editions.len() > 32 {
            return Err(invalid());
        }
        for edition in editions {
            validate(edition)?;
        }
        self.persist(session, run, messages, kind, payload, |tx| {
            if kind == "tool.completed" {
                require_chief_tool_run(tx, project, session, run)?;
            } else {
                let authorized: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM desktop_sessions WHERE project=?1 AND session=?2)",
                        params![project, session],
                        |r| r.get(0),
                    )
                    .map_err(sql_error)?;
                if !authorized {
                    return Err(EngineError::new(
                        "invalid_producer",
                        "Expected a run in the publication project.",
                    ));
                }
            }
            tx.execute_batch(SCHEMA).map_err(sql_error)?;
            let receipts = editions
                .iter()
                .map(|edition| {
                    insert_publication(
                        tx,
                        project,
                        edition.name,
                        edition.media_type,
                        (Some(session), Some(run)),
                        edition.bytes,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            check_active()?;
            let mut payload = payload.clone();
            payload["workflowReceipt"] = serde_json::json!({"editions":receipts});
            Ok(Some(payload))
        })
    }
}

fn require_chief_tool_run(
    tx: &rusqlite::Transaction<'_>,
    project: &str,
    session: &str,
    run: &str,
) -> Result<()> {
    let authorized: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM events e JOIN desktop_sessions s ON s.session=e.session
             LEFT JOIN run_actors a ON a.run=e.run
             WHERE s.project=?1 AND e.session=?2 AND e.run=?3 AND e.kind='run.started'
             AND a.run IS NULL AND json_extract(e.payload,'$.source') IS NOT 'direct')",
            params![project, session, run],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    if !authorized {
        return Err(EngineError::new(
            "inactive_run",
            "Expected an active chief conversation run in this project.",
        ));
    }
    Ok(())
}
