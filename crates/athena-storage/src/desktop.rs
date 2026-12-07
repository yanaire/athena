use super::{files, interrupt, running, sql_error, OptionalExtension, Result, Store};
use athena_core::desktop::AppearancePreferences;
pub use athena_core::desktop::{Project, Selection, Session};
use athena_core::EngineError;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const MAX_WORKSPACE_STATE_BYTES: usize = 1024 * 1024;
const MAX_DISMISSED_MIGRATIONS: usize = 32;

fn workspace_state_error() -> EngineError {
    EngineError::new(
        "workspace_state_storage",
        "Workspace recovery storage is unavailable.",
    )
}

pub struct DesktopStore(Store);

#[derive(Debug)]
pub struct BoundModel {
    pub model: String,
    pub tools: bool,
    pub reasoning_level: Option<String>,
}

impl DesktopStore {
    pub fn open(path: &Path, windows_acl_helper: Option<PathBuf>) -> Result<Self> {
        Self::open_path(path, true, windows_acl_helper)
    }

    pub fn open_existing(path: &Path) -> Result<Self> {
        Self::open_path(path, false, None)
    }

    fn open_path(path: &Path, create: bool, windows_acl_helper: Option<PathBuf>) -> Result<Self> {
        let store = Store::open_path(path, create, windows_acl_helper)?;
        {
            let mut state = store.state()?;
            let tx = state
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("desktop.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("reminder.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("measurement.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("bots.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("knowledge.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("extensions.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("engineering.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("providers.sql"))
                .map_err(sql_error)?;
            tx.execute_batch(include_str!("migration-workspace.sql"))
                .map_err(sql_error)?;
            super::providers::collect_provider_keys(&store, &tx)?;
            tx.commit().map_err(sql_error)?;
        }
        Ok(Self(store))
    }

    pub fn journal(&self) -> &Store {
        &self.0
    }

    pub fn storage_directory(&self) -> &Path {
        self.0.path.parent().expect("database paths have a parent")
    }

    pub fn appearance_preferences(&self) -> Result<Option<AppearancePreferences>> {
        load_appearance_preferences(&self.0.state()?.db)
    }

    pub fn save_appearance_preferences(&self, preferences: &AppearancePreferences) -> Result<()> {
        validate_migration_dismissals(&preferences.dismissed_migration_fingerprints)?;
        let mut state = self.0.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let mut merged = preferences.clone();
        let saved = load_appearance_preferences(&tx)?;
        merged.sidebar_collapsed = merged
            .sidebar_collapsed
            .or(saved.as_ref().and_then(|saved| saved.sidebar_collapsed));
        let mut fingerprints =
            saved.map_or_else(Vec::new, |saved| saved.dismissed_migration_fingerprints);
        for fingerprint in &merged.dismissed_migration_fingerprints {
            if !fingerprints.contains(fingerprint) {
                fingerprints.push(fingerprint.clone());
            }
        }
        fingerprints.drain(..fingerprints.len().saturating_sub(MAX_DISMISSED_MIGRATIONS));
        merged.dismissed_migration_fingerprints = fingerprints;
        let json = serde_json::to_string(&merged).map_err(super::decode_error)?;
        tx.execute(
            "INSERT INTO desktop_appearance_preferences(singleton, preferences) VALUES (1, ?1)
                 ON CONFLICT(singleton) DO UPDATE SET preferences=excluded.preferences",
            [json],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)
    }

    pub fn selection(&self) -> Result<Selection> {
        let mut state = self.0.state()?;
        let tx = state.db.transaction().map_err(sql_error)?;
        snapshot(&tx)
    }

    pub(super) fn change(
        &self,
        mutate: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Selection> {
        let mut state = self.0.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        mutate(&tx)?;
        let selection = snapshot(&tx)?;
        tx.commit().map_err(sql_error)?;
        Ok(selection)
    }

    pub fn create_project(&self, project: &str, name: &str) -> Result<Selection> {
        self.create_project_with_setup(project, name, None, None)
    }

    pub fn create_project_with_setup(
        &self,
        project: &str,
        name: &str,
        description: Option<&str>,
        starter_session: Option<(&str, &str)>,
    ) -> Result<Selection> {
        let name = checked_name(name)?;
        let description = description.map(str::trim).filter(|text| !text.is_empty());
        if description.is_some_and(|text| {
            text.len() > 4096
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        }) {
            return Err(EngineError::new(
                "invalid_project_description",
                "Enter a project description of at most 4096 bytes using plain text.",
            ));
        }
        self.change(|tx| {
            tx.execute(
                "INSERT INTO desktop_projects(id,name) VALUES (?1,?2)",
                params![project, name],
            )
            .map_err(sql_error)?;
            if let Some(description) = description {
                tx.execute(
                    "INSERT INTO desktop_project_descriptions(project, description) VALUES (?1, ?2)",
                    params![project, description],
                )
                .map_err(sql_error)?;
            }
            if let Some((session, title)) = starter_session {
                insert_session(tx, project, session, checked_name(title)?)?;
                select_session(tx, project, session)?;
            }
            select_project(tx, project)
        })
    }

    pub fn select_project(&self, project: &str) -> Result<Selection> {
        self.change(|tx| select_project(tx, project))
    }

    pub fn create_session(&self, project: &str, session: &str, name: &str) -> Result<Selection> {
        let name = checked_name(name)?;
        self.change(|tx| {
            select_project(tx, project)?;
            insert_session(tx, project, session, name)?;
            select_session(tx, project, session)
        })
    }

    /// Pin a dedicated conversation per project and persistent actor.
    pub fn open_bot_session(
        &self,
        project: &str,
        bot: &str,
        revision: i64,
        new_session: &str,
    ) -> Result<Selection> {
        self.change(|tx|{
            let (name,saved,enabled):(String,i64,bool)=tx.query_row(
                "SELECT name,revision,enabled FROM bot_profiles WHERE project=?1 AND bot=?2 ORDER BY revision DESC LIMIT 1",
                params![project,bot],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(sql_error)?
                .ok_or_else(||EngineError::new("bot_not_found","The selected bot is unavailable."))?;
            if revision!=saved{return Err(EngineError::new("bot_revision_changed","The bot profile has changed."));}
            if !enabled{return Err(EngineError::new("bot_disabled","The bot is disabled."));}
            let existing:Option<String>=tx.query_row("SELECT session FROM bot_sessions WHERE project=?1 AND bot=?2",params![project,bot],|r|r.get(0)).optional().map_err(sql_error)?;
            if existing.is_none(){
                insert_session(tx,project,new_session,&name)?;
                tx.execute("INSERT INTO bot_sessions(project,bot,session) VALUES (?1,?2,?3)",params![project,bot,new_session]).map_err(sql_error)?;
            }
            select_session(tx,project,existing.as_deref().unwrap_or(new_session))?;
            select_project(tx,project)
        })
    }

    /// Create a worker journal without adding it to the user's conversation list.
    pub fn create_detached_session(&self, project: &str, session: &str, name: &str) -> Result<()> {
        self.create_internal_session(project, session, name, None)
    }

    /// Reserve a private worker journal for one active research command in this project.
    pub fn create_research_tool_session(
        &self,
        project: &str,
        session: &str,
        parent_run: &str,
    ) -> Result<()> {
        self.create_internal_session(project, session, "Research tool task", Some(parent_run))
    }

    fn create_internal_session(
        &self,
        project: &str,
        session: &str,
        name: &str,
        parent_run: Option<&str>,
    ) -> Result<()> {
        let name = checked_name(name)?;
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        if let Some(parent) = parent_run {
            let active: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs r JOIN desktop_sessions s ON s.session=r.session
                 WHERE r.run=?1 AND r.state='running' AND s.project=?2)",
                params![parent, project], |row| row.get(0),
            ).map_err(sql_error)?;
            if !active {
                return Err(EngineError::new(
                    "invalid_research_parent",
                    "The research run is unavailable in this project.",
                ));
            }
        }
        insert_session(&tx, project, session, name)?;
        tx.execute(
            "INSERT INTO desktop_internal_sessions(session,parent_run) VALUES (?1,?2)",
            params![session, parent_run],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)
    }

    pub fn select_session(&self, project: &str, session: &str) -> Result<Selection> {
        self.change(|tx| {
            select_session(tx, project, session)?;
            select_project(tx, project)
        })
    }

    pub fn rename_session(&self, project: &str, session: &str, name: &str) -> Result<Selection> {
        let name = checked_name(name)?;
        self.change(|tx| {
            let selected: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_selection d
                     JOIN desktop_projects p ON p.id=d.project
                     WHERE d.singleton=1 AND p.id=?1 AND p.active_session=?2)",
                    params![project, session],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            if !selected {
                return Err(missing_session());
            }
            require_visible_session(tx, project, session)?;
            super::migration::pi_archive::require_writable(tx, session)?;
            tx.execute(
                "UPDATE desktop_sessions SET name=?3 WHERE project=?1 AND session=?2",
                params![project, session, name],
            )
            .map_err(sql_error)?;
            Ok(())
        })
    }

    pub fn rename_session_any(
        &self,
        project: &str,
        session: &str,
        name: &str,
    ) -> Result<Selection> {
        let name = checked_name(name)?;
        self.change(|tx| {
            require_visible_session(tx, project, session)?;
            super::migration::pi_archive::require_writable(tx, session)?;
            tx.execute(
                "UPDATE desktop_sessions SET name=?3 WHERE project=?1 AND session=?2",
                params![project, session, name],
            )
            .map_err(sql_error)?;
            Ok(())
        })
    }

    pub fn all_visible_sessions(&self) -> Result<std::collections::BTreeMap<String, Vec<Session>>> {
        let state = self.0.state()?;
        let mut stmt = state
            .db
            .prepare(
                "SELECT project, session, name FROM desktop_sessions
                 WHERE session NOT IN (SELECT session FROM desktop_internal_sessions)
                 ORDER BY seq DESC",
            )
            .map_err(sql_error)?;
        let mut map: std::collections::BTreeMap<String, Vec<Session>> =
            std::collections::BTreeMap::new();
        let rows = stmt
            .query_map([], |row| {
                let project: String = row.get(0)?;
                Ok((
                    project.clone(),
                    Session {
                        id: row.get(1)?,
                        project_id: project,
                        name: row.get(2)?,
                        bot_id: None,
                    },
                ))
            })
            .map_err(sql_error)?;
        for row in rows {
            let (project, session) = row.map_err(sql_error)?;
            map.entry(project).or_default().push(session);
        }
        Ok(map)
    }

    pub fn delete_session(&self, project: &str, session: &str) -> Result<Selection> {
        self.change(|tx| {
            require_visible_session(tx, project, session)?;
            let replacement: Option<String> = tx
                .query_row(
                    "SELECT session FROM desktop_sessions
                     WHERE project=?1 AND session!=?2
                       AND session NOT IN (SELECT session FROM desktop_internal_sessions)
                     ORDER BY seq DESC LIMIT 1",
                    params![project, session],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sql_error)?;
            tx.execute(
                "UPDATE desktop_projects SET active_session=?2 WHERE id=?1 AND active_session=?3",
                params![project, replacement, session],
            )
            .map_err(sql_error)?;
            for sql in [
                "DELETE FROM desktop_internal_sessions WHERE session=?1",
                "DELETE FROM bot_deliveries WHERE session=?1",
                "DELETE FROM bot_sessions WHERE session=?1",
                "DELETE FROM desktop_sessions WHERE session=?1",
                "DELETE FROM events WHERE session=?1",
                "DELETE FROM context_messages WHERE session=?1",
                "DELETE FROM messages WHERE session=?1",
                "DELETE FROM run_actors WHERE run IN (SELECT run FROM runs WHERE session=?1)",
                "DELETE FROM runs WHERE session=?1",
                "DELETE FROM sessions WHERE session=?1",
            ] {
                let _ = tx.execute(sql, [session]);
            }
            Ok(())
        })
    }

    pub fn delete_project(&self, project: &str) -> Result<Selection> {
        self.change(|tx| {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM desktop_projects WHERE id=?1)",
                    [project],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            if !exists {
                return Err(missing_project());
            }
            let replacement: Option<String> = tx
                .query_row(
                    "SELECT id FROM desktop_projects WHERE id!=?1 ORDER BY seq DESC LIMIT 1",
                    [project],
                    |row| row.get(0),
                )
                .optional()
                .map_err(sql_error)?;
            tx.execute(
                "UPDATE desktop_selection SET project=?1 WHERE singleton=1 AND project=?2",
                params![replacement, project],
            )
            .map_err(sql_error)?;
            tx.execute(
                "UPDATE desktop_projects SET active_session=NULL WHERE id=?1",
                [project],
            )
            .map_err(sql_error)?;
            let mut stmt = tx
                .prepare("SELECT session FROM desktop_sessions WHERE project=?1")
                .map_err(sql_error)?;
            let sessions: Vec<String> = stmt
                .query_map([project], |row| row.get(0))
                .map_err(sql_error)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(sql_error)?;
            drop(stmt);
            for session in &sessions {
                for sql in [
                    "DELETE FROM desktop_internal_sessions WHERE session=?1",
                    "DELETE FROM bot_deliveries WHERE session=?1",
                    "DELETE FROM bot_sessions WHERE session=?1",
                    "DELETE FROM desktop_sessions WHERE session=?1",
                    "DELETE FROM events WHERE session=?1",
                    "DELETE FROM context_messages WHERE session=?1",
                    "DELETE FROM messages WHERE session=?1",
                    "DELETE FROM run_actors WHERE run IN (SELECT run FROM runs WHERE session=?1)",
                    "DELETE FROM runs WHERE session=?1",
                    "DELETE FROM sessions WHERE session=?1",
                ] {
                    let _ = tx.execute(sql, [session]);
                }
            }
            for sql in [
                "DELETE FROM native_publications WHERE project=?1",
                "DELETE FROM knowledge_notes WHERE project=?1",
                "DELETE FROM project_memory WHERE project=?1",
                "DELETE FROM bot_memory WHERE project=?1",
                "DELETE FROM bot_models WHERE project=?1",
                "DELETE FROM bot_route_settings WHERE project=?1",
                "DELETE FROM bot_retirements WHERE project=?1",
                "DELETE FROM bot_profiles WHERE project=?1",
                "DELETE FROM bots WHERE project=?1",
                "DELETE FROM bot_roster_initialized WHERE project=?1",
                "DELETE FROM native_engineering_executions WHERE project=?1",
                "DELETE FROM native_engineering_policies WHERE project=?1",
                "DELETE FROM native_reminder_occurrences WHERE project=?1",
                "DELETE FROM native_reminder_schedules WHERE project=?1",
                "DELETE FROM native_measurement_occurrences WHERE project=?1",
                "DELETE FROM native_measurement_schedules WHERE project=?1",
                "DELETE FROM http_mcp_calls WHERE project=?1",
                "DELETE FROM http_mcp_registrations WHERE project=?1",
                "DELETE FROM extension_pins WHERE project=?1",
                "DELETE FROM extension_settings WHERE project=?1",
                "DELETE FROM desktop_project_descriptions WHERE project=?1",
                "DELETE FROM desktop_model_bindings WHERE project=?1",
            ] {
                let _ = tx.execute(sql, [project]);
            }
            tx.execute("DELETE FROM desktop_projects WHERE id=?1", [project])
                .map_err(sql_error)?;
            Ok(())
        })
    }

    pub fn require_project(&self, project: &str) -> Result<()> {
        let exists: bool = self
            .0
            .state()?
            .db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM desktop_projects WHERE id=?1)",
                [project],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        if !exists {
            return Err(missing_project());
        }
        Ok(())
    }

    /// Return a validated, project-scoped private directory for v0.4.0 feature state
    /// without altering the SQLite schema (`PRAGMA user_version = 1`).
    pub fn v040_project_dir(&self, project: &str, namespace: &str) -> Result<PathBuf> {
        let valid_segment = |segment: &str| {
            !segment.is_empty()
                && segment.len() <= 64
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        if !valid_segment(project) || !valid_segment(namespace) {
            return Err(EngineError::new(
                "invalid_v040_scope",
                "Project and feature namespace identifiers must be safe ASCII segments.",
            ));
        }
        self.require_project(project)?;
        let root = self.0.path.with_extension("v040");
        let project_dir = root.join(project);
        let target = project_dir.join(namespace);
        let helper = self.0.windows_acl_helper.as_deref();
        files::private_directory(&root, true, helper)?;
        files::private_directory(&project_dir, true, helper)?;
        files::private_directory(&target, true, helper)?;
        Ok(target)
    }

    fn workspace_state_path(&self, project: &str) -> Result<PathBuf> {
        // Keep case-sensitive project IDs distinct on case-insensitive filesystems.
        let project_hash = Sha256::digest(project.as_bytes());
        Ok(self
            .v040_project_dir(project, "workspace")?
            .join(format!("{project_hash:x}.json")))
    }

    pub fn load_workspace_state(&self, project: &str) -> Result<Option<Vec<u8>>> {
        let path = self.workspace_state_path(project)?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(workspace_state_error()),
        };
        files::validate_file(&path, self.0.windows_acl_helper.as_deref())
            .map_err(|_| workspace_state_error())?;
        if metadata.len() > MAX_WORKSPACE_STATE_BYTES as u64 {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .and_then(|file| {
                file.take((MAX_WORKSPACE_STATE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
            })
            .map_err(|_| workspace_state_error())?;
        Ok((bytes.len() <= MAX_WORKSPACE_STATE_BYTES).then_some(bytes))
    }

    pub fn save_workspace_state(&self, project: &str, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_WORKSPACE_STATE_BYTES {
            return Err(EngineError::new(
                "workspace_state_limit",
                "Workspace recovery is full.",
            ));
        }
        let path = self.workspace_state_path(project)?;
        let dir = path.parent().ok_or_else(workspace_state_error)?;
        let mut staged =
            tempfile::NamedTempFile::new_in(dir).map_err(|_| workspace_state_error())?;
        files::protect_temporary(staged.path(), self.0.windows_acl_helper.as_deref())
            .map_err(|_| workspace_state_error())?;
        staged
            .write_all(bytes)
            .and_then(|()| staged.as_file().sync_all())
            .map_err(|_| workspace_state_error())?;
        staged.persist(&path).map_err(|_| workspace_state_error())?;
        #[cfg(unix)]
        fs::File::open(dir)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| workspace_state_error())?;
        Ok(())
    }

    pub fn require_session(&self, project: &str, session: &str) -> Result<()> {
        let exists: bool = self
            .0
            .state()?
            .db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM desktop_sessions WHERE project=?1 AND session=?2)",
                params![project, session],
                |row| row.get(0),
            )
            .map_err(sql_error)?;
        if !exists {
            return Err(missing_session());
        }
        Ok(())
    }

    /// A dedicated bot conversation is bound to its registered lead on every admission.
    pub fn require_session_lead(
        &self,
        project: &str,
        session: &str,
        lead: Option<&str>,
    ) -> Result<()> {
        self.require_writable_session(project, session)?;
        let expected: Option<String> = self
            .0
            .state()?
            .db
            .query_row(
                "SELECT bot FROM bot_sessions WHERE project=?1 AND session=?2",
                params![project, session],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error)?;
        if expected.as_deref().is_some_and(|owner| Some(owner) != lead) {
            return Err(EngineError::new(
                "wrong_session_actor",
                "This direct conversation belongs to another bot.",
            ));
        }
        Ok(())
    }

    pub fn require_visible_session(&self, project: &str, session: &str) -> Result<()> {
        require_visible_session(&self.journal().state()?.db, project, session)
    }

    pub fn require_writable_session(&self, project: &str, session: &str) -> Result<()> {
        self.require_visible_session(project, session)?;
        let state = self.0.state()?;
        super::migration::pi_archive::require_writable(&state.db, session)
    }

    pub fn select_model(&self, project: &str, model: &str, tools: bool) -> Result<Selection> {
        self.select_bound_model(project, model, tools, None)
    }

    pub fn select_bound_model(
        &self,
        project: &str,
        model: &str,
        tools: bool,
        binding: Option<&str>,
    ) -> Result<Selection> {
        self.change(|tx| write_bound_model(tx, project, model, tools, binding, None))
    }

    pub fn session_model(&self, project: &str, session: &str) -> Result<(String, bool)> {
        let model = self.read_selection(project, session, None)?;
        Ok((model.model, model.tools))
    }

    pub fn bound_session_model(
        &self,
        project: &str,
        session: &str,
        binding: &str,
        accept_legacy: bool,
    ) -> Result<(String, bool)> {
        let model = self.bound_session_selection(project, session, binding, accept_legacy)?;
        Ok((model.model, model.tools))
    }

    pub fn bound_session_selection(
        &self,
        project: &str,
        session: &str,
        binding: &str,
        accept_legacy: bool,
    ) -> Result<BoundModel> {
        self.read_selection(project, session, Some((binding, accept_legacy)))
    }

    fn read_selection(
        &self,
        project: &str,
        session: &str,
        expected: Option<(&str, bool)>,
    ) -> Result<BoundModel> {
        let state = self.0.state()?;
        let (model, tools, binding, reasoning_level): (Option<String>, _, Option<String>, _) = state
            .db
            .query_row(
                "SELECT p.model,p.model_tools,b.binding,r.reasoning_level FROM desktop_sessions s
                 JOIN desktop_projects p ON p.id=s.project
                 LEFT JOIN desktop_model_bindings b ON b.project=p.id
                 LEFT JOIN desktop_project_reasoning r ON r.project=b.project
                 WHERE s.project=?1 AND s.session=?2",
                params![project, session],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(sql_error)?
            .ok_or_else(missing_session)?;
        super::migration::pi_archive::require_writable(&state.db, session)?;
        if let Some((required, accept_legacy)) = expected {
            if !binding
                .as_deref()
                .map_or(accept_legacy, |bound| bound == required)
            {
                return Err(EngineError::new(
                    "model_binding_changed",
                    "Choose a model from the configured provider before sending this project.",
                ));
            }
        }
        Ok(BoundModel {
            model: model.ok_or_else(|| EngineError::new("no_model", "Select a model first."))?,
            tools,
            reasoning_level,
        })
    }

    /// Reopening a selected conversation reconciles a dead writer before replay.
    pub fn recover_session(&self, project: &str, session: &str) -> Result<()> {
        self.require_session(project, session)?;
        let mut state = self.0.state()?;
        if state.leases.contains_key(session) {
            return Ok(());
        }
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let Some(run) = running(&tx, session)? else {
            return Ok(());
        };
        let key = tx
            .query_row("SELECT id FROM sessions WHERE session=?1", [session], |r| {
                r.get(0)
            })
            .map_err(sql_error)?;
        let _lease = match files::lease(&self.0.path, key, self.0.windows_acl_helper.as_deref()) {
            Ok(lease) => lease,
            Err(error) if error.code == "session_busy" => return Ok(()),
            Err(error) => return Err(error),
        };
        interrupt(&tx, session, &run)?;
        tx.commit().map_err(sql_error)
    }
}

pub(super) fn write_bound_model(
    tx: &Transaction<'_>,
    project: &str,
    model: &str,
    tools: bool,
    binding: Option<&str>,
    reasoning_level: Option<&str>,
) -> Result<()> {
    let updated = tx
        .execute(
            "UPDATE desktop_projects SET model=?2,model_tools=?3 WHERE id=?1",
            params![project, model, tools],
        )
        .map_err(sql_error)?;
    if updated == 0 {
        return Err(missing_project());
    }
    tx.execute(
        "DELETE FROM desktop_model_bindings WHERE project=?1",
        [project],
    )
    .map_err(sql_error)?;
    if let Some(binding) = binding {
        tx.execute(
            "INSERT INTO desktop_model_bindings(project,binding) VALUES(?1,?2)",
            params![project, binding],
        )
        .map_err(sql_error)?;
    }
    if let Some(reasoning_level) = reasoning_level {
        tx.execute(
            "INSERT INTO desktop_project_reasoning(project,reasoning_level) VALUES (?1,?2)",
            params![project, reasoning_level],
        )
        .map_err(sql_error)?;
    }
    Ok(())
}

fn load_appearance_preferences(db: &Connection) -> Result<Option<AppearancePreferences>> {
    let saved: Option<String> = db
        .query_row(
            "SELECT preferences FROM desktop_appearance_preferences WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?;
    saved
        .map(|json| serde_json::from_str(&json).map_err(super::decode_error))
        .transpose()
}

fn validate_migration_dismissals(fingerprints: &[String]) -> Result<()> {
    if fingerprints.len() > MAX_DISMISSED_MIGRATIONS
        || fingerprints
            .iter()
            .any(|hash| super::blob_store::validate_sha(hash).is_err())
    {
        return Err(EngineError::new(
            "invalid_migration_dismissals",
            "Use at most 32 SHA-256 fingerprints for dismissed migrations.",
        ));
    }
    Ok(())
}

pub(super) fn checked_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return Err(EngineError::new(
            "invalid_name",
            "Enter a name of 1 to 256 bytes on one line.",
        ));
    }
    Ok(name)
}

fn missing_project() -> EngineError {
    EngineError::new("project_not_found", "Project is unavailable.")
}

fn missing_session() -> EngineError {
    EngineError::new(
        "session_not_found",
        "Conversation is unavailable in this project.",
    )
}

fn require_visible_session(db: &Connection, project: &str, session: &str) -> Result<()> {
    let visible: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_sessions s WHERE s.project=?1 AND s.session=?2
             AND NOT EXISTS (SELECT 1 FROM desktop_internal_sessions i WHERE i.session=s.session))",
            params![project, session],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    if !visible {
        return Err(missing_session());
    }
    Ok(())
}

fn select_project(tx: &Transaction<'_>, project: &str) -> Result<()> {
    let updated = tx
        .execute(
            "UPDATE desktop_selection SET project=?1 WHERE singleton=1
             AND EXISTS (SELECT 1 FROM desktop_projects WHERE id=?1)",
            [project],
        )
        .map_err(sql_error)?;
    if updated == 0 {
        return Err(missing_project());
    }
    Ok(())
}

fn select_session(tx: &Transaction<'_>, project: &str, session: &str) -> Result<()> {
    let updated = tx
        .execute(
            "UPDATE desktop_projects SET active_session=?2 WHERE id=?1
             AND EXISTS (SELECT 1 FROM desktop_sessions WHERE project=?1 AND session=?2)
             AND NOT EXISTS (SELECT 1 FROM desktop_internal_sessions WHERE session=?2)",
            params![project, session],
        )
        .map_err(sql_error)?;
    if updated == 0 {
        return Err(missing_session());
    }
    Ok(())
}

pub(super) fn insert_session(
    tx: &Transaction<'_>,
    project: &str,
    session: &str,
    name: &str,
) -> Result<()> {
    tx.execute("INSERT INTO sessions(session) VALUES (?1)", [session])
        .map_err(sql_error)?;
    tx.execute(
        "INSERT INTO desktop_sessions(session,project,name) VALUES (?1,?2,?3)",
        params![session, project, name],
    )
    .map_err(sql_error)?;
    Ok(())
}

fn snapshot(tx: &Transaction<'_>) -> Result<Selection> {
    let (selected_project_id, selected_session_id): (Option<String>, Option<String>) = tx
        .query_row(
            "SELECT s.project,p.active_session FROM desktop_selection s
             LEFT JOIN desktop_projects p ON p.id=s.project WHERE s.singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    let mut projects = tx
        .prepare(
            "SELECT p.id,p.name,p.model,p.model_tools,b.binding,r.reasoning_level,d.description FROM desktop_projects p
             LEFT JOIN desktop_model_bindings b ON b.project=p.id
             LEFT JOIN desktop_project_reasoning r ON r.project=b.project
             LEFT JOIN desktop_project_descriptions d ON d.project=p.id ORDER BY p.seq",
        )
        .map_err(sql_error)?;
    let projects = projects
        .query_map([], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                model: row.get(2)?,
                model_tools: row.get(3)?,
                model_binding: row.get(4)?,
                reasoning_level: row.get(5)?,
                description: row.get(6)?,
            })
        })
        .map_err(sql_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql_error)?;
    let mut sessions = tx
        .prepare("SELECT s.session,s.project,s.name,b.bot FROM desktop_sessions s LEFT JOIN bot_sessions b ON b.project=s.project AND b.session=s.session WHERE s.project=?1
            AND NOT EXISTS (SELECT 1 FROM desktop_internal_sessions t WHERE t.session=s.session) ORDER BY s.seq")
        .map_err(sql_error)?;
    let sessions = sessions
        .query_map([&selected_project_id], |row| {
            Ok(Session {
                id: row.get(0)?,
                project_id: row.get(1)?,
                name: row.get(2)?,
                bot_id: row.get(3)?,
            })
        })
        .map_err(sql_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql_error)?;
    Ok(Selection {
        projects,
        sessions,
        selected_project_id,
        selected_session_id,
    })
}
