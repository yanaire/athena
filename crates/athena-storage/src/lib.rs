//! Versioned native session database. Each session has at most one writer across hosts.
#![forbid(unsafe_code)]

pub mod blob_store;
pub mod book;
mod bots;
pub mod dataset_registry;
mod desktop;
pub mod engineering;
pub mod extensions;
mod files;
pub mod fts_index;
pub mod http_mcp;
pub mod knowledge;
pub mod measurement;
pub mod migration;
pub mod nifti_brick;
pub mod nifti_mip;
pub mod nifti_mpr;
pub mod notebook_input;
pub mod providers;
pub mod publication;
pub mod reminder;
pub mod research_bundle;
pub mod signal_tile;

pub use blob_store::{BlobRef, ScientificBlobStore, StoreQuota};
pub use bots::{BotDelivery, BotDispatch, BotDraft, BotProfile, BotRole, BotRunReceipt, BotTask};
pub use dataset_registry::{DatasetEntry, DatasetFormat, DatasetRegistry};
pub use desktop::{BoundModel, DesktopStore, Project, Selection, Session};

use athena_core::{EngineError, Event, Message, Role};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

type Result<T> = std::result::Result<T, EngineError>;

pub struct Store {
    path: PathBuf,
    windows_acl_helper: Option<PathBuf>,
    state: Mutex<State>,
}

struct State {
    db: Connection,
    // Keeping these handles open owns the kernel locks even between transactions.
    leases: HashMap<String, (String, files::Lease)>,
}

enum RunStart<'a> {
    User(&'a str),
    Bot(&'a str, bots::Admission<'a>),
    Tool(&'a str),
    StudyResume,
}

fn sql_error(_: rusqlite::Error) -> EngineError {
    EngineError::new("storage_error", "Native session database operation failed.")
}

fn invalid_store() -> EngineError {
    EngineError::new(
        "incompatible_store",
        "Expected an Athena native session database with schema version 1.",
    )
}

fn decode_error(_: serde_json::Error) -> EngineError {
    EngineError::new("storage_error", "Invalid native session record.")
}

fn busy() -> EngineError {
    EngineError::new("session_busy", "Another run owns this session.")
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_path(path, true, None)
    }

    /// Replay and inspection should never initialize a new database on a miss.
    pub fn open_existing(path: &Path) -> Result<Self> {
        Self::open_path(path, false, None)
    }

    fn open_path(path: &Path, create: bool, windows_acl_helper: Option<PathBuf>) -> Result<Self> {
        let path = files::prepare_database(path, create, windows_acl_helper.as_deref())?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let db = Connection::open_with_flags(&path, flags).map_err(sql_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(sql_error)?;
        let id: i64 = db
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(sql_error)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(sql_error)?;
        if id != 0x4154_4841 || version != 1 {
            return Err(invalid_store());
        }
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;",
        )
        .map_err(sql_error)?;
        db.execute_batch(include_str!("run-actors.sql"))
            .map_err(sql_error)?;
        db.execute_batch(include_str!("pi-archive.sql"))
            .map_err(sql_error)?;
        Ok(Self {
            path,
            windows_acl_helper,
            state: Mutex::new(State {
                db,
                leases: HashMap::new(),
            }),
        })
    }

    fn state(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| EngineError::new("storage_error", "Native store unavailable."))
    }

    pub fn begin_run(&self, session: &str, run: &str, user: &str) -> Result<Event> {
        self.begin_run_internal(session, run, RunStart::User(user))
    }

    /// Own a regular run lease without inserting a synthetic conversation message.
    pub fn begin_tool_run(&self, session: &str, run: &str, tool: &str) -> Result<Event> {
        self.begin_run_internal(session, run, RunStart::Tool(tool))
    }

    /// Resume a study without inserting another conversation message.
    pub fn begin_study_resume(&self, session: &str, run: &str) -> Result<Event> {
        self.begin_run_internal(session, run, RunStart::StudyResume)
    }

    pub fn begin_bot_run(
        &self,
        project: &str,
        session: &str,
        run: &str,
        task: &str,
        user: &str,
    ) -> Result<Event> {
        self.begin_run_internal(
            session,
            run,
            RunStart::Bot(user, bots::Admission { project, task }),
        )
    }

    fn begin_run_internal(&self, session: &str, run: &str, start: RunStart<'_>) -> Result<Event> {
        if [session, run]
            .iter()
            .any(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
        {
            return Err(EngineError::new(
                "invalid_id",
                "Expected a session and run identifier of 1 to 256 bytes.",
            ));
        }
        let mut state = self.state()?;
        if state.leases.contains_key(session) {
            return Err(busy());
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        migration::pi_archive::require_writable(&tx, session)?;
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE run=?1)",
                [run],
                |r| r.get::<_, bool>(0),
            )
            .map_err(sql_error)?
        {
            return Err(EngineError::new(
                "duplicate_run",
                "Run identifiers cannot be reused.",
            ));
        }
        tx.execute(
            "INSERT INTO sessions (session) VALUES (?1) ON CONFLICT(session) DO NOTHING",
            [session],
        )
        .map_err(sql_error)?;
        let session_key: i64 = tx
            .query_row("SELECT id FROM sessions WHERE session=?1", [session], |r| {
                r.get(0)
            })
            .map_err(sql_error)?;
        let lease = files::lease(&self.path, session_key, self.windows_acl_helper.as_deref())?;
        if let Some(stale) = running(&tx, session)? {
            interrupt(&tx, session, &stale)?;
        }
        tx.execute(
            "INSERT INTO runs (run, session, state) VALUES (?1,?2,'running')",
            params![run, session],
        )
        .map_err(sql_error)?;
        let payload = match start {
            RunStart::User(user) | RunStart::Bot(user, _) => {
                if let RunStart::Bot(_, admission) = start {
                    bots::admit(&tx, session, run, user, admission)?;
                }
                let message = Message::text(Role::User, user);
                append_messages(&tx, run, std::slice::from_ref(&message))?;
                json!({"message":message})
            }
            RunStart::Tool(tool) => json!({"source":"direct","tool":tool}),
            RunStart::StudyResume => {
                json!({"continuation":true,"label":"Resume autonomous research"})
            }
        };
        let event = append_event(&tx, session, run, "run.started", &payload)?;
        tx.commit().map_err(sql_error)?;
        state
            .leases
            .insert(session.to_owned(), (run.to_owned(), lease));
        Ok(event)
    }

    /// Returns the provider context, including the active run. Failed exchanges remain in replay.
    pub fn history(&self, session: &str) -> Result<Vec<Message>> {
        self.history_bounded(session, usize::MAX)
    }

    pub fn history_bounded(&self, session: &str, max_bytes: usize) -> Result<Vec<Message>> {
        self.history_for_actor(session, None, max_bytes)
    }

    pub fn bot_history_bounded(
        &self,
        session: &str,
        bot: &str,
        max_bytes: usize,
    ) -> Result<Vec<Message>> {
        self.history_for_actor(session, Some(bot), max_bytes)
    }

    fn history_for_actor(
        &self,
        session: &str,
        bot: Option<&str>,
        max_bytes: usize,
    ) -> Result<Vec<Message>> {
        let mut state = self.state()?;
        // A single read snapshot keeps the size preflight and loaded messages consistent.
        let tx = state.db.transaction().map_err(sql_error)?;
        let bytes: i64 = tx
            .query_row(
                "SELECT COALESCE(SUM(octet_length(body)),0) FROM native_model_context
                 WHERE session=?1 AND bot IS ?2",
                params![session, bot],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if !usize::try_from(bytes).is_ok_and(|size| size <= max_bytes) {
            return Err(EngineError::new(
                "context_limit",
                "Session history exceeds the context budget.",
            ));
        }
        let mut stmt = tx
            .prepare("SELECT body FROM native_model_context WHERE session=?1 AND bot IS ?2 ORDER BY phase,seq")
            .map_err(sql_error)?;
        let rows = stmt
            .query_map(params![session, bot], |r| r.get::<_, String>(0))
            .map_err(sql_error)?;
        rows.map(|row| serde_json::from_str(&row.map_err(sql_error)?).map_err(decode_error))
            .collect()
    }

    pub fn record_event(
        &self,
        session: &str,
        run: &str,
        kind: &str,
        payload: &Value,
    ) -> Result<Event> {
        self.checkpoint(session, run, &[], kind, payload)
    }

    pub fn checkpoint(
        &self,
        session: &str,
        run: &str,
        messages: &[Message],
        kind: &str,
        payload: &Value,
    ) -> Result<Event> {
        if matches!(
            kind,
            "run.started" | "run.completed" | "run.cancelled" | "run.failed" | "run.interrupted"
        ) {
            return Err(EngineError::new(
                "invalid_event",
                "Run lifecycle events require a lifecycle transition.",
            ));
        }
        self.persist(session, run, messages, kind, payload, |_| Ok(None))
    }

    pub fn complete(
        &self,
        session: &str,
        run: &str,
        messages: &[Message],
        payload: &Value,
    ) -> Result<Event> {
        self.persist(session, run, messages, "run.completed", payload, |_| {
            Ok(None)
        })
    }

    pub fn finish(&self, session: &str, run: &str, kind: &str, payload: &Value) -> Result<Event> {
        if !matches!(kind, "run.failed" | "run.cancelled") {
            return Err(EngineError::new(
                "invalid_event",
                "Expected a failure or cancellation event.",
            ));
        }
        self.persist(session, run, &[], kind, payload, |_| Ok(None))
    }

    fn persist(
        &self,
        session: &str,
        run: &str,
        messages: &[Message],
        kind: &str,
        payload: &Value,
        prepare_payload: impl FnOnce(&Transaction<'_>) -> Result<Option<Value>>,
    ) -> Result<Event> {
        let terminal = matches!(kind, "run.completed" | "run.failed" | "run.cancelled");
        let mut state = self.state()?;
        if !state
            .leases
            .get(session)
            .is_some_and(|(owner, _)| owner == run)
        {
            return Err(EngineError::new(
                "inactive_run",
                "This writer does not own the session run.",
            ));
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let active: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE session=?1 AND run=?2 AND state='running')",
                params![session, run],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        if !active {
            return Err(EngineError::new(
                "inactive_run",
                "The session run has closed.",
            ));
        }
        let prepared = prepare_payload(&tx)?;
        append_messages(&tx, run, messages)?;
        let event = append_event(
            &tx,
            session,
            run,
            kind,
            prepared.as_ref().unwrap_or(payload),
        )?;
        if terminal {
            tx.execute("UPDATE runs SET state=?2 WHERE run=?1", params![run, kind])
                .map_err(sql_error)?;
        }
        tx.commit().map_err(sql_error)?;
        if terminal {
            state.leases.remove(session);
        }
        Ok(event)
    }

    /// Last resort when a dropped task cannot persist its terminal event. Releasing
    /// the kernel lease lets a later transaction reconcile the durable running row.
    pub fn abandon(&self, session: &str, run: &str) {
        if let Ok(mut state) = self.state() {
            if state
                .leases
                .get(session)
                .is_some_and(|(owner, _)| owner == run)
            {
                state.leases.remove(session);
            }
        }
    }

    pub fn replay(&self, session: &str, after: u64) -> Result<Vec<Event>> {
        self.read_events(session, after, -1)
    }

    /// Highest durable cursor at the start of an inspection or replay request.
    pub fn last_seq(&self, session: &str) -> Result<u64> {
        let state = self.state()?;
        migration::pi_archive::require_journal(&state.db, session)?;
        let seq: i64 = state
            .db
            .query_row(
                "SELECT COALESCE(MAX(seq),0) FROM events WHERE session=?1",
                [session],
                |r| r.get(0),
            )
            .map_err(sql_error)?;
        u64::try_from(seq).map_err(|_| invalid_store())
    }

    /// Fetch a bounded page with an exclusive cursor. Pass the last sequence for the next page.
    pub fn replay_page(&self, session: &str, after: u64, limit: usize) -> Result<Vec<Event>> {
        if !(1..=256).contains(&limit) {
            return Err(EngineError::new(
                "invalid_page_size",
                "Replay pages contain between 1 and 256 events.",
            ));
        }
        self.read_events(session, after, limit as i64)
    }

    fn read_events(&self, session: &str, after: u64, limit: i64) -> Result<Vec<Event>> {
        let state = self.state()?;
        migration::pi_archive::require_journal(&state.db, session)?;
        let Ok(after) = i64::try_from(after) else {
            return Ok(vec![]);
        };
        let mut stmt = state
            .db
            .prepare(
                "SELECT e.seq,e.run,e.kind,e.payload,a.bot,a.task FROM events e
                 LEFT JOIN run_actors a ON a.run=e.run
                 WHERE e.session=?1 AND e.seq>?2 ORDER BY e.seq LIMIT ?3",
            )
            .map_err(sql_error)?;
        let rows = stmt
            .query_map(params![session, after, limit], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(sql_error)?;
        rows.map(|row| {
            let (seq, run, kind, body, bot, task) = row.map_err(sql_error)?;
            let mut event = envelope(
                session,
                &run,
                u64::try_from(seq).map_err(|_| invalid_store())?,
                &kind,
                serde_json::from_str(&body).map_err(decode_error)?,
            );
            if let (Some(bot), Some(task)) = (bot, task) {
                event.bot_id = bot;
                event.task_id = task;
            }
            Ok(event)
        })
        .collect()
    }
}

fn running(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    tx.query_row(
        "SELECT run FROM runs WHERE session=?1 AND state='running'",
        [session],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql_error)
}

fn interrupt(tx: &Transaction<'_>, session: &str, run: &str) -> Result<()> {
    tx.execute(
        "UPDATE runs SET state='run.interrupted' WHERE run=?1",
        [run],
    )
    .map_err(sql_error)?;
    append_event(
        tx,
        session,
        run,
        "run.interrupted",
        &json!({"reason":"writer_disconnected"}),
    )?;
    Ok(())
}

fn append_messages(tx: &Transaction<'_>, run: &str, messages: &[Message]) -> Result<()> {
    for msg in messages {
        tx.execute(
            "INSERT INTO messages(run,body) VALUES(?1,?2)",
            params![run, serde_json::to_string(msg).map_err(decode_error)?],
        )
        .map_err(sql_error)?;
    }
    Ok(())
}

fn append_event(
    tx: &Transaction<'_>,
    session: &str,
    run: &str,
    kind: &str,
    payload: &Value,
) -> Result<Event> {
    let seq: i64 = tx
        .query_row(
            "INSERT INTO events(session,seq,run,kind,payload)
        SELECT ?1, COALESCE(MAX(seq),0)+1, ?2, ?3, ?4 FROM events WHERE session=?1 RETURNING seq",
            params![session, run, kind, payload.to_string()],
            |r| r.get(0),
        )
        .map_err(sql_error)?;
    let mut event = envelope(
        session,
        run,
        u64::try_from(seq).map_err(|_| invalid_store())?,
        kind,
        payload.clone(),
    );
    let actor: Option<(String, String)> = tx
        .query_row(
            "SELECT bot,task FROM run_actors WHERE run=?1",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sql_error)?;
    if let Some((bot, task)) = actor {
        event.bot_id = bot;
        event.task_id = task;
    }
    Ok(event)
}

fn envelope(session: &str, run: &str, seq: u64, kind: &str, payload: Value) -> Event {
    Event {
        version: 1,
        seq,
        session_id: session.into(),
        run_id: run.into(),
        task_id: run.into(),
        bot_id: "chief".into(),
        kind: kind.into(),
        payload,
    }
}
