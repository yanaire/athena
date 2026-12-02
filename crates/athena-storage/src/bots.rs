use super::{decode_error, sql_error, DesktopStore, Result};
use athena_core::{EngineError, Message, Role};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::Serialize;
use std::str::FromStr;

const MAX_BOTS: i64 = 64;
const MAX_NOTE: usize = 16 * 1024;
const MAX_PENDING: i64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BotRole {
    Overall,
    Mission,
    Worker,
    Reviewer,
}

impl BotRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Overall => "overall",
            Self::Mission => "mission",
            Self::Worker => "worker",
            Self::Reviewer => "reviewer",
        }
    }
}

impl FromStr for BotRole {
    type Err = EngineError;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "overall" => Ok(Self::Overall),
            "mission" => Ok(Self::Mission),
            "worker" => Ok(Self::Worker),
            "reviewer" => Ok(Self::Reviewer),
            _ => Err(EngineError::new("invalid_role", "Unknown bot role.")),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BotProfile {
    pub project: String,
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub role: BotRole,
    pub instructions: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(rename = "modelTools")]
    pub model_tools: bool,
    #[serde(rename = "providerProfileId", skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    #[serde(rename = "reasoningLevel", skip_serializing_if = "Option::is_none")]
    pub reasoning_level: Option<String>,
}

pub struct BotDraft<'a> {
    pub name: &'a str,
    pub role: BotRole,
    pub instructions: &'a str,
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct BotRunReceipt {
    pub project: String,
    pub session: String,
    pub task_id: String,
    pub run_id: String,
    pub bot_id: String,
    pub bot_revision: i64,
    pub role: BotRole,
    pub state: String,
}

#[derive(Debug, Serialize)]
pub struct BotDelivery {
    pub sequence: i64,
    pub task_id: String,
    pub project: String,
    pub session: String,
    pub bot_id: String,
    pub bot_revision: i64,
    pub body: String,
    pub source_run: Option<String>,
    pub run_id: Option<String>,
}

pub struct BotDispatch<'a> {
    pub project: &'a str,
    pub session: &'a str,
    pub bot: &'a str,
    pub task: &'a str,
    pub body: &'a str,
    pub source_run: Option<&'a str>,
}

pub struct BotTask {
    pub delivery: BotDelivery,
    pub profile: BotProfile,
    pub memory: String,
    pub source_text: Option<String>,
}

pub(crate) struct Admission<'a> {
    pub project: &'a str,
    pub task: &'a str,
}

fn missing() -> EngineError {
    EngineError::new("bot_not_found", "Bot is unavailable in this project.")
}

// The admission transaction sees all deliveries, including siblings admitted by another host.
fn check_handoff_tree(db: &Connection, project: &str, source: &str, target: &str) -> Result<()> {
    let mut cursor = Some(source.to_owned());
    let mut root = None;
    for depth in 0..4 {
        let Some(run) = cursor.take() else { break };
        let (task,bot,parent):(String,String,Option<String>)=db.query_row(
            "SELECT d.task,d.target,d.source_run FROM bot_deliveries d JOIN runs r ON r.run=d.run
             WHERE d.project=?1 AND d.run=?2 AND r.state='run.completed'",params![project,run],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional().map_err(sql_error)?.ok_or_else(missing_run)?;
        if bot == target {
            return Err(EngineError::new(
                if depth == 0 {
                    "self_handoff"
                } else {
                    "delegation_cycle"
                },
                "A handoff cannot revisit a bot in its ancestry.",
            ));
        }
        root = Some(task);
        cursor = parent;
    }
    if cursor.is_some() {
        return Err(EngineError::new(
            "delegation_depth",
            "This handoff exceeds the maximum delegation depth.",
        ));
    }
    let count: i64 = db
        .query_row(
            "WITH RECURSIVE family(task,run) AS (
           SELECT task,run FROM bot_deliveries WHERE project=?1 AND task=?2
           UNION SELECT d.task,d.run FROM bot_deliveries d JOIN family f ON d.source_run=f.run
                  WHERE d.project=?1 LIMIT 32
         ) SELECT COUNT(*) FROM family",
            params![project, root],
            |r| r.get(0),
        )
        .map_err(sql_error)?;
    if count >= 32 {
        return Err(EngineError::new(
            "delegation_budget",
            "This delegation tree already contains 32 tasks.",
        ));
    }
    Ok(())
}

fn missing_delivery() -> EngineError {
    EngineError::new(
        "delivery_not_found",
        "Bot delivery is unavailable in this conversation.",
    )
}

fn missing_run() -> EngineError {
    EngineError::new(
        "bot_run_not_found",
        "Bot run is unavailable in this project or conversation.",
    )
}

fn invalid_id(id: &str) -> bool {
    id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn validate_text(value: &str, limit: usize, empty_allowed: bool) -> Result<()> {
    if (!empty_allowed && value.trim().is_empty()) || value.len() > limit {
        return Err(EngineError::new(
            "invalid_bot_text",
            "Bot text is empty or exceeds its byte limit.",
        ));
    }
    Ok(())
}

fn role_column(row: &Row<'_>, column: usize) -> rusqlite::Result<BotRole> {
    let value: String = row.get(column)?;
    value.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn profile_row(row: &Row<'_>) -> rusqlite::Result<BotProfile> {
    Ok(BotProfile {
        project: row.get(0)?,
        id: row.get(1)?,
        revision: row.get(2)?,
        name: row.get(3)?,
        role: role_column(row, 4)?,
        instructions: row.get(5)?,
        enabled: row.get(6)?,
        model: row.get(7)?,
        model_tools: row.get(8)?,
        provider_profile_id: row.get(9)?,
        reasoning_level: row.get(10)?,
    })
}

fn profile(db: &Connection, project: &str, bot: &str) -> Result<BotProfile> {
    db.query_row(
        "SELECT p.project,p.bot,p.revision,p.name,p.role,p.instructions,p.enabled,m.model,COALESCE(m.tools,0),
                s.provider_profile_id,s.reasoning_level
         FROM bot_profiles p LEFT JOIN bot_models m ON m.project=p.project AND m.bot=p.bot
         LEFT JOIN bot_route_settings s ON (s.project,s.bot,s.revision)=(p.project,p.bot,p.revision)
         WHERE p.project=?1 AND p.bot=?2 ORDER BY p.revision DESC LIMIT 1",
        params![project, bot],
        profile_row,
    )
    .optional()
    .map_err(sql_error)?
    .ok_or_else(missing)
}

fn write_profile(
    db: &Connection,
    project: &str,
    bot: &str,
    revision: i64,
    draft: BotDraft<'_>,
    model: Option<(&str, bool)>,
    settings: Option<(Option<&str>, Option<&str>)>,
) -> Result<BotProfile> {
    validate_text(draft.name, 256, false)?;
    validate_text(draft.instructions, MAX_NOTE, true)?;
    if draft.name.chars().any(char::is_control) {
        return Err(EngineError::new("invalid_name", "Bot names use one line."));
    }
    db.execute(
        "INSERT INTO bot_profiles(project,bot,revision,name,role,instructions,enabled) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![project,bot,revision,draft.name.trim(),draft.role.as_str(),draft.instructions,draft.enabled],
    ).map_err(sql_error)?;
    if let Some((tag, tools)) = model {
        validate_text(tag, 256, false)?;
        if tag.chars().any(char::is_control) {
            return Err(EngineError::new(
                "invalid_model",
                "Bot model must use one line.",
            ));
        }
        db.execute(
            "INSERT INTO bot_models(project,bot,model,tools) VALUES (?1,?2,?3,?4)
             ON CONFLICT(project,bot) DO UPDATE SET model=excluded.model,tools=excluded.tools",
            params![project, bot, tag, tools],
        )
        .map_err(sql_error)?;
    } else if settings.is_some() {
        db.execute(
            "DELETE FROM bot_models WHERE project=?1 AND bot=?2",
            params![project, bot],
        )
        .map_err(sql_error)?;
    }
    if let Some((provider_profile_id, reasoning_level)) = settings {
        if provider_profile_id.is_some_and(invalid_id)
            || reasoning_level.is_some_and(|level| {
                level.is_empty()
                    || level.len() > 32
                    || !level.bytes().all(|b| b.is_ascii_lowercase())
            })
        {
            return Err(EngineError::new(
                "invalid_bot_route",
                "Invalid bot provider or reasoning level.",
            ));
        }
        db.execute(
            "INSERT INTO bot_route_settings(project,bot,revision,provider_profile_id,reasoning_level)
             VALUES (?1,?2,?3,?4,?5)",
            params![project, bot, revision, provider_profile_id, reasoning_level],
        )
        .map_err(sql_error)?;
    } else {
        db.execute(
            "INSERT INTO bot_route_settings(project,bot,revision,provider_profile_id,reasoning_level)
             SELECT project,bot,?3,provider_profile_id,reasoning_level FROM bot_route_settings
             WHERE project=?1 AND bot=?2 AND revision=?3-1",
            params![project, bot, revision],
        )
        .map_err(sql_error)?;
    }
    profile(db, project, bot)
}

fn delivery_row(row: &Row<'_>) -> rusqlite::Result<BotDelivery> {
    Ok(BotDelivery {
        sequence: row.get(0)?,
        task_id: row.get(1)?,
        project: row.get(2)?,
        session: row.get(3)?,
        bot_id: row.get(4)?,
        bot_revision: row.get(5)?,
        body: row.get(6)?,
        source_run: row.get(7)?,
        run_id: row.get(8)?,
    })
}

fn delivery(db: &Connection, project: &str, session: &str, task: &str) -> Result<BotDelivery> {
    db.query_row(
        "SELECT seq,task,project,session,target,profile_revision,body,source_run,run
         FROM bot_deliveries WHERE project=?1 AND session=?2 AND task=?3",
        params![project, session, task],
        delivery_row,
    )
    .optional()
    .map_err(sql_error)?
    .ok_or_else(missing_delivery)
}

fn memory(db: &Connection, project: &str, bot: &str) -> Result<String> {
    Ok(db
        .query_row(
            "SELECT body FROM bot_memory WHERE project=?1 AND bot=?2",
            params![project, bot],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?
        .unwrap_or_default())
}

fn source_text(db: &Connection, run: &str) -> Result<String> {
    let body: String = db
        .query_row(
            "SELECT body FROM messages WHERE run=?1 ORDER BY seq DESC LIMIT 1",
            [run],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    let message: Message = serde_json::from_str(&body).map_err(decode_error)?;
    if message.role != Role::Assistant {
        return Err(missing_run());
    }
    validate_text(&message.content, MAX_NOTE, false)?;
    Ok(message.content)
}

fn available(bot: &BotProfile) -> Result<()> {
    if !bot.enabled {
        return Err(EngineError::new("bot_disabled", "This bot is disabled."));
    }
    Ok(())
}

fn authorize_delivery(delivery: &BotDelivery, bot: &BotProfile) -> Result<()> {
    if delivery.run_id.is_some() {
        return Err(EngineError::new(
            "delivery_claimed",
            "This delivery already has a run.",
        ));
    }
    available(bot)?;
    if bot.revision != delivery.bot_revision {
        return Err(EngineError::new(
            "bot_revision_changed",
            "Create a new delivery for the current bot profile.",
        ));
    }
    Ok(())
}

/// Runs inside the existing session lease transaction, so a failed or concurrent
/// admission cannot consume the delivery or leave a half-created run.
pub(crate) fn admit(
    tx: &Transaction<'_>,
    session: &str,
    run: &str,
    user: &str,
    admission: Admission<'_>,
) -> Result<()> {
    let task = delivery(tx, admission.project, session, admission.task)?;
    let bot = profile(tx, admission.project, &task.bot_id)?;
    authorize_delivery(&task, &bot)?;
    if task.body != user {
        return Err(EngineError::new(
            "delivery_content_changed",
            "The run prompt must match its durable delivery.",
        ));
    }
    tx.execute(
        "UPDATE bot_deliveries SET run=?1 WHERE task=?2",
        params![run, admission.task],
    )
    .map_err(sql_error)?;
    tx.execute(
        "INSERT INTO run_actors(run,bot,task) VALUES (?1,?2,?3)",
        params![run, bot.id, task.task_id],
    )
    .map_err(sql_error)?;
    Ok(())
}

impl DesktopStore {
    fn bot_transaction<T>(&self, write: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let result = write(&tx)?;
        tx.commit().map_err(sql_error)?;
        Ok(result)
    }

    /// Provision the native desktop roster once. Existing identities, profile
    /// revisions and user-defined profiles are never replaced.
    pub fn ensure_default_team(&self, project: &str) -> Result<()> {
        self.require_project(project)?;
        self.bot_transaction(|tx| {
            // Older projects reserved this identifier for the implicit project coordinator.
            // Materialize that same identity so it can participate in frozen research plans.
            if tx.execute("INSERT INTO bots(project,id) VALUES (?1,'chief') ON CONFLICT DO NOTHING", [project]).map_err(sql_error)? != 0 {
                write_profile(tx,project,"chief",1,BotDraft {
                    name:"Chief",role:BotRole::Overall,enabled:true,
                    instructions:"Coordinate the research objective and report conclusions supported by the recorded evidence.",
                },None,None)?;
            }
            let inserted = tx.execute("INSERT INTO bot_roster_initialized(project) VALUES (?1) ON CONFLICT DO NOTHING", [project]).map_err(sql_error)?;
            if inserted == 0 { return Ok(()); }
            let mut count: i64 = tx.query_row("SELECT COUNT(*) FROM bots WHERE project=?1 AND id<>'chief'", [project],|row|row.get(0)).map_err(sql_error)?;
            for (id,name,role,instructions) in [
                ("paper-explorer","Paper Explorer",BotRole::Worker,"Check literature and source evidence. Cite only records that were actually supplied or retrieved."),
                ("data-analyst","Data Analyst",BotRole::Worker,"Analyze the supplied data and report measured results, methods and uncertainty."),
                ("engineering-bot","Engineering Bot",BotRole::Mission,"Design and evaluate engineering tasks. Distinguish predictions from executed experiments."),
                ("research-verifier","Research Verifier",BotRole::Reviewer,"Independently verify claims against the available evidence and report discrepancies."),
            ] {
                if count >= MAX_BOTS { break; }
                let created=tx.execute("INSERT INTO bots(project,id) VALUES (?1,?2) ON CONFLICT DO NOTHING",params![project,id]).map_err(sql_error)?;
                if created > 0 {
                    write_profile(tx,project,id,1,BotDraft{name,role,instructions,enabled:true},None,None)?;
                    count+=1;
                }
            }
            Ok(())
        })
    }

    /// Preserve historical run identities and receipts when removing a profile.
    pub fn retire_bot(&self, project: &str, bot: &str, revision: i64) -> Result<()> {
        if bot == "chief" {
            return Err(EngineError::new(
                "reserved_bot",
                "The project coordinator cannot be removed.",
            ));
        }
        self.bot_transaction(|tx| {
            let current = profile(tx, project, bot)?;
            if revision != current.revision {
                return Err(EngineError::new(
                    "bot_revision_changed",
                    "The bot profile has changed.",
                ));
            }
            let created = tx
                .execute(
                    "INSERT INTO bot_retirements(project,bot) VALUES(?1,?2) ON CONFLICT DO NOTHING",
                    params![project, bot],
                )
                .map_err(sql_error)?;
            if created > 0 {
                let next = revision.checked_add(1).ok_or_else(|| {
                    EngineError::new("bot_limit", "The profile revision limit was reached.")
                })?;
                write_profile(
                    tx,
                    project,
                    bot,
                    next,
                    BotDraft {
                        name: &current.name,
                        role: current.role,
                        instructions: &current.instructions,
                        enabled: false,
                    },
                    None,
                    None,
                )?;
            }
            Ok(())
        })
    }

    pub fn create_bot(&self, project: &str, bot: &str, draft: BotDraft<'_>) -> Result<BotProfile> {
        self.create_bot_with_model(project, bot, draft, None)
    }

    pub fn create_bot_with_model(
        &self,
        project: &str,
        bot: &str,
        draft: BotDraft<'_>,
        model: Option<(&str, bool)>,
    ) -> Result<BotProfile> {
        self.create_bot_with_route(project, bot, draft, model, (None, None))
    }

    pub fn create_bot_with_route(
        &self,
        project: &str,
        bot: &str,
        draft: BotDraft<'_>,
        model: Option<(&str, bool)>,
        settings: (Option<&str>, Option<&str>),
    ) -> Result<BotProfile> {
        self.require_project(project)?;
        if invalid_id(bot) || bot == "chief" {
            return Err(EngineError::new(
                "invalid_id",
                "Expected a stable bot identifier; chief is reserved.",
            ));
        }
        self.bot_transaction(|tx| {
            let count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM bots WHERE project=?1 AND id<>'chief'",
                    [project],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            if count >= MAX_BOTS {
                return Err(EngineError::new(
                    "bot_limit",
                    "The project bot limit was reached.",
                ));
            }
            let inserted = tx
                .execute(
                    "INSERT INTO bots(project,id) VALUES (?1,?2) ON CONFLICT DO NOTHING",
                    params![project, bot],
                )
                .map_err(sql_error)?;
            if inserted == 0 {
                return Err(EngineError::new(
                    "duplicate_bot",
                    "Bot identifiers cannot be reused within a project.",
                ));
            }
            write_profile(tx, project, bot, 1, draft, model, Some(settings))
        })
    }

    pub fn revise_bot(
        &self,
        project: &str,
        bot: &str,
        expected: i64,
        draft: BotDraft<'_>,
    ) -> Result<BotProfile> {
        self.revise_bot_with_model(project, bot, expected, draft, None)
    }

    pub fn revise_bot_with_model(
        &self,
        project: &str,
        bot: &str,
        expected: i64,
        draft: BotDraft<'_>,
        model: Option<(&str, bool)>,
    ) -> Result<BotProfile> {
        self.revise_bot_with_route(project, bot, expected, draft, model, None)
    }

    /// A supplied route replaces its model and settings. Legacy edits keep omitted settings.
    pub fn revise_bot_with_route(
        &self,
        project: &str,
        bot: &str,
        expected: i64,
        draft: BotDraft<'_>,
        model: Option<(&str, bool)>,
        settings: Option<(Option<&str>, Option<&str>)>,
    ) -> Result<BotProfile> {
        if bot == "chief" {
            return Err(EngineError::new(
                "reserved_bot",
                "The project coordinator uses the project model and built-in role.",
            ));
        }
        self.bot_transaction(|tx| {
            let retired: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM bot_retirements WHERE project=?1 AND bot=?2)",
                    params![project, bot],
                    |r| r.get(0),
                )
                .map_err(sql_error)?;
            if retired {
                return Err(EngineError::new(
                    "bot_removed",
                    "This bot has been removed.",
                ));
            }
            let current = profile(tx, project, bot)?;
            if current.revision != expected {
                return Err(EngineError::new(
                    "bot_revision_changed",
                    "The bot profile has changed.",
                ));
            }
            let next = expected.checked_add(1).ok_or_else(|| {
                EngineError::new("bot_limit", "The bot profile revision limit was reached.")
            })?;
            write_profile(tx, project, bot, next, draft, model, settings)
        })
    }

    pub fn bot(&self, project: &str, bot: &str) -> Result<BotProfile> {
        profile(&self.journal().state()?.db, project, bot)
    }

    pub fn bots(&self, project: &str) -> Result<Vec<BotProfile>> {
        self.require_project(project)?;
        let state = self.journal().state()?;
        let mut stmt = state.db.prepare(
            "SELECT p.project,p.bot,p.revision,p.name,p.role,p.instructions,p.enabled,m.model,COALESCE(m.tools,0),
                    s.provider_profile_id,s.reasoning_level
             FROM bot_profiles p LEFT JOIN bot_models m ON m.project=p.project AND m.bot=p.bot
             LEFT JOIN bot_route_settings s ON (s.project,s.bot,s.revision)=(p.project,p.bot,p.revision)
             WHERE p.project=?1 AND NOT EXISTS(SELECT 1 FROM bot_retirements x WHERE x.project=p.project AND x.bot=p.bot) AND p.revision=(SELECT MAX(r.revision) FROM bot_profiles r
               WHERE r.project=p.project AND r.bot=p.bot) ORDER BY p.bot",
        ).map_err(sql_error)?;
        let rows = stmt.query_map([project], profile_row).map_err(sql_error)?;
        rows.map(|row| row.map_err(sql_error)).collect()
    }

    pub fn set_bot_memory(&self, project: &str, bot: &str, body: &str) -> Result<()> {
        validate_text(body, MAX_NOTE, true)?;
        self.bot_transaction(|tx| {
            profile(tx, project, bot)?;
            tx.execute(
                "INSERT INTO bot_memory(project,bot,body) VALUES (?1,?2,?3)
                 ON CONFLICT(project,bot) DO UPDATE SET body=excluded.body",
                params![project, bot, body],
            )
            .map_err(sql_error)?;
            Ok(())
        })
    }

    pub fn bot_memory(&self, project: &str, bot: &str) -> Result<String> {
        let state = self.journal().state()?;
        profile(&state.db, project, bot)?;
        memory(&state.db, project, bot)
    }

    pub fn dispatch_bot(&self, input: BotDispatch<'_>) -> Result<BotDelivery> {
        self.dispatch_bot_revision(input, None)
    }

    pub fn dispatch_bot_revision(
        &self,
        input: BotDispatch<'_>,
        expected: Option<i64>,
    ) -> Result<BotDelivery> {
        self.require_session(input.project, input.session)?;
        if invalid_id(input.task) {
            return Err(EngineError::new(
                "invalid_id",
                "Expected a stable delivery identifier.",
            ));
        }
        validate_text(input.body, MAX_NOTE, false)?;
        self.bot_transaction(|tx| {
            crate::migration::pi_archive::require_writable(tx, input.session)?;
            let bot = profile(tx, input.project, input.bot)?;
            available(&bot)?;
            if expected.is_some_and(|revision| revision != bot.revision) {
                return Err(EngineError::new("bot_revision_changed", "The bot profile has changed."));
            }
            let pending: i64 = tx.query_row(
                "SELECT COUNT(*) FROM bot_deliveries WHERE project=?1 AND session=?2 AND target=?3
                 AND profile_revision=?4 AND run IS NULL",
                params![input.project,input.session,input.bot,bot.revision], |row| row.get(0),
            ).map_err(sql_error)?;
            if pending >= MAX_PENDING {
                return Err(EngineError::new("delivery_limit", "The bot inbox is full."));
            }
            if let Some(run) = input.source_run {
                check_handoff_tree(tx,input.project,run,input.bot)?;
                source_text(tx, run)?;
            }
            let inserted = tx.execute(
                "INSERT INTO bot_deliveries(task,project,session,target,profile_revision,body,source_run)
                 VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(task) DO NOTHING",
                params![input.task,input.project,input.session,input.bot,bot.revision,input.body,input.source_run],
            ).map_err(sql_error)?;
            if inserted == 0 {
                return Err(EngineError::new("duplicate_delivery", "Delivery identifiers cannot be reused."));
            }
            delivery(tx, input.project, input.session, input.task)
        })
    }

    /// Remove a staged desktop request only if it never acquired a run.
    pub fn discard_unadmitted_direct_bot_delivery(
        &self,
        project: &str,
        session: &str,
        task: &str,
    ) -> Result<()> {
        self.bot_transaction(|tx| {
            tx.execute(
                "DELETE FROM bot_deliveries WHERE project=?1 AND session=?2 AND task=?3 AND run IS NULL AND source_run IS NULL",
                params![project,session,task],
            ).map_err(sql_error)?;
            Ok(())
        })
    }

    pub fn bot_inbox(
        &self,
        project: &str,
        session: &str,
        bot: &str,
        after: i64,
    ) -> Result<Vec<BotDelivery>> {
        self.require_session(project, session)?;
        let state = self.journal().state()?;
        profile(&state.db, project, bot)?;
        let mut stmt = state.db.prepare(
            "SELECT seq,task,project,session,target,profile_revision,body,source_run,run FROM bot_deliveries
             WHERE project=?1 AND session=?2 AND target=?3 AND seq>?4 ORDER BY seq LIMIT 64",
        ).map_err(sql_error)?;
        let rows = stmt
            .query_map(params![project, session, bot, after], delivery_row)
            .map_err(sql_error)?;
        rows.map(|row| row.map_err(sql_error)).collect()
    }

    pub fn bot_task(&self, project: &str, session: &str, task: &str) -> Result<BotTask> {
        let mut state = self.journal().state()?;
        let tx = state.db.transaction().map_err(sql_error)?;
        let delivery = delivery(&tx, project, session, task)?;
        let profile = profile(&tx, project, &delivery.bot_id)?;
        authorize_delivery(&delivery, &profile)?;
        let memory = memory(&tx, project, &delivery.bot_id)?;
        let source_text = delivery
            .source_run
            .as_deref()
            .map(|run| source_text(&tx, run))
            .transpose()?;
        Ok(BotTask {
            delivery,
            profile,
            memory,
            source_text,
        })
    }

    pub fn bot_run(&self, project: &str, session: &str, run: &str) -> Result<BotRunReceipt> {
        let state = self.journal().state()?;
        state.db.query_row(
            "SELECT d.project,d.session,d.task,r.run,a.bot,d.profile_revision,p.role,r.state
             FROM bot_deliveries d JOIN run_actors a ON a.run=d.run JOIN runs r ON r.run=d.run
             JOIN bot_profiles p ON p.project=d.project AND p.bot=d.target AND p.revision=d.profile_revision
             WHERE d.project=?1 AND d.session=?2 AND d.run=?3",
            params![project,session,run], |row| Ok(BotRunReceipt {
                project:row.get(0)?, session:row.get(1)?, task_id:row.get(2)?, run_id:row.get(3)?,
                bot_id:row.get(4)?, bot_revision:row.get(5)?, role:role_column(row,6)?, state:row.get(7)?,
            }),
        ).optional().map_err(sql_error)?.ok_or_else(missing_run)
    }

    /// Older journal entries have no context policy and cannot prove blinding.
    pub fn isolated_provider_run(
        &self,
        project: &str,
        session: &str,
        run: &str,
        expected_provider: Option<&str>,
        model: &str,
    ) -> Result<bool> {
        self.require_session(project, session)?;
        self.journal()
            .state()?
            .db
            .query_row(
                "SELECT count(*) > 0 AND count(*) = count(CASE WHEN json_extract(payload,'$.context_policy')='isolated-v1'
                  AND json_extract(payload,'$.model')=?3
                  AND trim(COALESCE(json_extract(payload,'$.provider'), '')) != ''
                  AND (?4 IS NULL OR json_extract(payload,'$.provider')=?4) THEN 1 END)
                  FROM events WHERE session=?1 AND run=?2 AND kind='model.requested'",
                params![session, run, model, expected_provider],
                |r| r.get(0),
            )
            .map_err(sql_error)
    }

    /// Older journal entries have no context policy and cannot prove blinding.
    pub fn isolated_ollama_run(
        &self,
        project: &str,
        session: &str,
        run: &str,
        model: &str,
    ) -> Result<bool> {
        self.isolated_provider_run(project, session, run, Some("ollama"), model)
    }

    pub fn bot_run_messages(
        &self,
        project: &str,
        session: &str,
        run: &str,
    ) -> Result<Vec<Message>> {
        let receipt = self.bot_run(project, session, run)?;
        if receipt.state != "run.completed" {
            return Err(EngineError::new(
                "incomplete_bot_run",
                "Select a completed bot run.",
            ));
        }
        let state = self.journal().state()?;
        let mut stmt = state
            .db
            .prepare("SELECT body FROM messages WHERE run=?1 ORDER BY seq")
            .map_err(sql_error)?;
        let rows = stmt
            .query_map([run], |row| row.get::<_, String>(0))
            .map_err(sql_error)?;
        rows.map(|row| serde_json::from_str(&row.map_err(sql_error)?).map_err(decode_error))
            .collect()
    }
}
