//! Operator-owned notes and private model context in a selected desktop workspace.
use crate::{publication::Receipt, sql_error, DesktopStore, Result, Store};
use athena_core::EngineError;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum KnowledgeChange {
    Memory {
        expected: String,
        body: String,
    },
    Add {
        #[serde(rename = "requestId")]
        request_id: String,
        title: String,
        body: String,
        source: Option<Receipt>,
    },
    Edit {
        id: i64,
        revision: i64,
        title: String,
        body: String,
    },
    Pin {
        id: i64,
        revision: i64,
        pinned: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: i64,
    pub request_id: String,
    pub revision: i64,
    pub title: String,
    pub body: String,
    pub pinned: bool,
    pub source: Option<Receipt>,
    pub session_id: String,
    pub session_name: String,
    pub created_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Knowledge {
    pub project_id: String,
    pub bot_id: Option<String>,
    pub memory: String,
    pub notes: Vec<Note>,
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_knowledge", message)
}
fn conflict() -> EngineError {
    EngineError::new(
        "knowledge_conflict",
        "The record changed. Reload it before saving.",
    )
}

fn validate_note(title: &str, body: &str) -> Result<()> {
    if title.trim().is_empty()
        || title.len() > 192
        || title.chars().any(char::is_control)
        || body.trim().is_empty()
        || body.len() > 8192
        || body.contains('\0')
    {
        return Err(invalid(
            "Use a title within 192 bytes and a note within 8 KiB.",
        ));
    }
    Ok(())
}

fn scoped(db: &Connection, project: &str, session: &str, bot: Option<&str>) -> Result<()> {
    let selected: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM desktop_selection s JOIN desktop_projects p ON p.id=s.project WHERE p.id=?1 AND p.active_session=?2)", params![project,session], |r|r.get(0)).map_err(sql_error)?;
    if !selected {
        return Err(invalid("Open the selected project and conversation first."));
    }
    if let Some(bot) = bot {
        let active: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM bots b WHERE b.project=?1 AND b.id=?2 AND NOT EXISTS(SELECT 1 FROM bot_retirements x WHERE x.project=b.project AND x.bot=b.id))",params![project,bot],|r|r.get(0)).map_err(sql_error)?;
        if !active {
            return Err(invalid("The selected project bot is unavailable."));
        }
    }
    Ok(())
}

fn memory(db: &Connection, project: &str, bot: Option<&str>) -> Result<String> {
    let body = match bot {
        Some(id) => db.query_row(
            "SELECT body FROM bot_memory WHERE project=?1 AND bot=?2",
            params![project, id],
            |r| r.get(0),
        ),
        None => db.query_row(
            "SELECT body FROM project_memory WHERE project=?1",
            [project],
            |r| r.get(0),
        ),
    }
    .optional()
    .map_err(sql_error)?;
    Ok(body.unwrap_or_default())
}

impl Store {
    pub fn chief_memory(&self, project: &str) -> Result<String> {
        memory(&self.state()?.db, project, Some("chief"))
    }

    /// Private model input associated with the owning project, never a journal event.
    pub fn project_memory(&self, project: &str) -> Result<String> {
        memory(&self.state()?.db, project, None)
    }
}

fn read(db: &Connection, project: &str, bot: Option<&str>) -> Result<Knowledge> {
    let mut stmt = db.prepare("SELECT n.id,n.revision,n.title,n.body,n.pinned,n.source,n.session,s.name,n.created_at,n.request_id FROM knowledge_notes n JOIN desktop_sessions s ON s.project=n.project AND s.session=n.session WHERE n.project=?1 AND n.bot IS ?2 ORDER BY n.pinned DESC,n.id DESC").map_err(sql_error)?;
    let rows = stmt
        .query_map(params![project, bot], |row| {
            let source: Option<String> = row.get(5)?;
            let source = source
                .map(|value| serde_json::from_str(&value))
                .transpose()
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(Note {
                id: row.get(0)?,
                revision: row.get(1)?,
                title: row.get(2)?,
                body: row.get(3)?,
                pinned: row.get(4)?,
                source,
                session_id: row.get(6)?,
                session_name: row.get(7)?,
                created_at: row.get(8)?,
                request_id: row.get(9)?,
            })
        })
        .map_err(sql_error)?;
    Ok(Knowledge {
        project_id: project.into(),
        bot_id: bot.map(str::to_owned),
        memory: memory(db, project, bot)?,
        notes: rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sql_error)?,
    })
}

impl DesktopStore {
    pub fn knowledge(&self, project: &str, session: &str, bot: Option<&str>) -> Result<Knowledge> {
        let mut state = self.journal().state()?;
        let tx = state.db.transaction().map_err(sql_error)?;
        scoped(&tx, project, session, bot)?;
        read(&tx, project, bot)
    }
    pub fn change_knowledge(
        &self,
        project: &str,
        session: &str,
        bot: Option<&str>,
        change: KnowledgeChange,
    ) -> Result<Knowledge> {
        if let KnowledgeChange::Add {
            source: Some(pin), ..
        } = &change
        {
            // Validate the selected scope before reading source bytes. The write transaction
            // checks it again in case the user switched conversations in the meantime.
            scoped(&self.journal().state()?.db, project, session, bot)?;
            // Immutable published bytes must match their complete original receipt.
            if pin.project != project
                || self.publication(project, &pin.name, pin.version)?.0 != *pin
            {
                return Err(invalid(
                    "The selected source no longer matches this project edition.",
                ));
            }
        }
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        scoped(&tx, project, session, bot)?;
        crate::migration::pi_archive::require_writable(&tx, session)?;
        match change {
            KnowledgeChange::Memory { expected, body } => {
                if body.len() > 16 * 1024 || body.contains('\0') {
                    return Err(invalid("Memory must be valid text within 16 KiB."));
                }
                let stored = memory(&tx, project, bot)?;
                if stored != expected && stored != body {
                    return Err(conflict());
                }
                match bot {
                    Some(id) => tx.execute(
                        "INSERT INTO bot_memory(project,bot,body) VALUES (?1,?2,?3)
                         ON CONFLICT(project,bot) DO UPDATE SET body=excluded.body",
                        params![project, id, body],
                    ),
                    None => tx.execute(
                        "INSERT INTO project_memory(project,body) VALUES (?1,?2)
                         ON CONFLICT(project) DO UPDATE SET body=excluded.body",
                        params![project, body],
                    ),
                }
                .map_err(sql_error)?;
            }
            KnowledgeChange::Add {
                request_id,
                title,
                body,
                source,
            } => {
                validate_note(&title, &body)?;
                if request_id.len() != 36
                    || !request_id
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() || b == b'-')
                {
                    return Err(invalid("The note request needs a stable UUID."));
                }
                let source = source
                    .map(|r| serde_json::to_string(&r))
                    .transpose()
                    .map_err(crate::decode_error)?;
                let retry: Option<bool> = tx.query_row(
                    "SELECT bot IS ?3 AND session=?4 AND title=?5 AND body=?6 AND source IS ?7 FROM knowledge_notes
                     WHERE project=?1 AND request_id=?2",params![project,request_id,bot,session,title.trim(),body,source],
                     |row|row.get(0)).optional().map_err(sql_error)?;
                match retry {
                    Some(true) => (),
                    Some(false) => return Err(conflict()),
                    None => {
                        let count:i64 = tx.query_row("SELECT count(*) FROM knowledge_notes WHERE project=?1 AND bot IS ?2",
                            params![project,bot], |row|row.get(0)).map_err(sql_error)?;
                        if count >= 256 {
                            return Err(invalid(
                                "This notebook contains its maximum of 256 notes.",
                            ));
                        }
                        tx.execute("INSERT INTO knowledge_notes(request_id,project,bot,session,title,body,source) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                            params![request_id,project,bot,session,title.trim(),body,source]).map_err(sql_error)?;
                    }
                }
            }
            KnowledgeChange::Edit {
                id,
                revision,
                title,
                body,
            } => {
                validate_note(&title, &body)?;
                let changed = tx.execute(
                    "UPDATE knowledge_notes SET title=?1,body=?2,revision=revision+1 WHERE id=?3 AND project=?4 AND bot IS ?5 AND revision=?6",
                    params![title.trim(),body,id,project,bot,revision]).map_err(sql_error)?;
                if changed != 1 {
                    return Err(conflict());
                }
            }
            KnowledgeChange::Pin {
                id,
                revision,
                pinned,
            } => {
                let changed = tx.execute(
                    "UPDATE knowledge_notes SET pinned=?1,revision=revision+1 WHERE id=?2 AND project=?3 AND bot IS ?4 AND revision=?5",
                    params![pinned,id,project,bot,revision]).map_err(sql_error)?;
                if changed != 1 {
                    return Err(conflict());
                }
            }
        }
        let next = read(&tx, project, bot)?;
        tx.commit().map_err(sql_error)?;
        Ok(next)
    }
}
