//! CLI entry point for a bounded native Chief delegation wave.
use super::{read_prompt, write_json, ConfiguredProvider};
use athena_core::EngineError;
use athena_runtime::{
    team::{run_team, TeamLimits, TeamMember},
    CancellationToken, RunInput,
};
use athena_storage::DesktopStore;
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
    let result = run_team(
        &store,
        &project,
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
    result?;
    write_json(
        &json!({"project_id":project,"session_id":session,"run_id":run,"answer":answer,"children":children}),
    )
}
