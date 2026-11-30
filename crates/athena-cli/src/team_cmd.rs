//! CLI entry point for a bounded native Chief delegation wave.
use super::{read_prompt, write_json, ConfiguredProvider};
use athena_core::EngineError;
use athena_runtime::{
    team::{run_actor_team, TeamLimits, TeamMember, TeamRoute},
    CancellationToken, RunInput,
};
use athena_storage::{BotDispatch, DesktopStore};
use clap::Subcommand;
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

#[derive(Subcommand)]
pub(super) enum TeamCommand {
    /// Let Chief delegate one wave to an explicit list of registered project bots.
    Run {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        session: String,
        #[arg(long)]
        model: String,
        /// Coordinate the shared conversation as this registered bot. Omit to use Chief.
        #[arg(long)]
        lead: Option<String>,
        #[arg(long = "bot", required = true)]
        bots: Vec<String>,
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long, default_value_t = 32_768)]
        max_tokens: u64,
        #[arg(long, default_value_t = 120)]
        timeout_seconds: u64,
    },
}

pub(super) async fn execute(
    command: TeamCommand,
    configure: impl FnOnce() -> Result<ConfiguredProvider, EngineError>,
) -> Result<(), EngineError> {
    let TeamCommand::Run {
        db,
        project,
        session,
        model,
        bots,
        lead,
        prompt,
        max_tokens,
        timeout_seconds,
    } = command;
    let prompt = read_prompt(prompt, 16 * 1024)?;
    let store = DesktopStore::open_existing(&db)?;
    let provider = configure()?;
    let members: Vec<_> = bots
        .iter()
        .map(|bot_id| TeamMember {
            bot_id,
            revision: None,
        })
        .collect();
    let run = Uuid::new_v4().to_string();
    let cancel = CancellationToken::new();
    let signal_cancel = cancel.clone();
    let signal = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal_cancel.cancel();
        }
    });
    let mut answer = String::new();
    let mut round = 0;
    let mut children = Vec::<Value>::new();
    let lead_task = lead
        .as_deref()
        .map(|id| {
            let bot = store.bot(&project, id)?;
            if bot.model.as_deref().is_some_and(|bound| bound != model) {
                return Err(EngineError::new(
                    "model_mismatch",
                    "Use the model bound to the selected lead.",
                ));
            }
            let task = Uuid::new_v4().to_string();
            store.dispatch_bot_revision(
                BotDispatch {
                    project: &project,
                    session: &session,
                    task: &task,
                    bot: id,
                    body: &prompt,
                    source_run: None,
                },
                Some(bot.revision),
            )?;
            Ok(task)
        })
        .transpose()?;
    let result = run_actor_team(
        &store,
        TeamRoute {
            project: &project,
            lead_task: lead_task.as_deref(),
        },
        provider.adapter(),
        RunInput {
            session: &session,
            run: &run,
            model: &model,
            prompt: &prompt,
        },
        &TeamLimits {
            members: &members,
            max_tokens,
            timeout: Duration::from_secs(timeout_seconds),
        },
        cancel,
        |event| match event.kind.as_str() {
            "model.text_delta" => {
                let next = event.payload["round"].as_u64().unwrap_or_default();
                if round != next {
                    answer.clear();
                    round = next;
                }
                if let Some(text) = event.payload["text"].as_str() {
                    answer.push_str(text);
                }
            }
            "tool.completed" => {
                if let Some(results) = event.payload["result"]["children"].as_array() {
                    children.clone_from(results);
                }
            }
            _ => {}
        },
    )
    .await;
    signal.abort();
    if result.is_err() {
        if let Some(task) = lead_task.as_deref() {
            store.discard_unadmitted_direct_bot_delivery(&project, &session, task)?;
        }
    }
    result?;
    write_json(
        &json!({"bot_id":lead.as_deref().unwrap_or("chief"),"project_id":project,"session_id":session,"run_id":run,"answer":answer,"children":children}),
    )
}
