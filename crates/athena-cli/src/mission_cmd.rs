//! Operator controls for an isolated numeric research mission.
use athena_core::EngineError;
use athena_research::mission::{self, NewMission};
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use clap::{Args, Subcommand};
use serde_json::json;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct Scope {
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

impl Scope {
    fn store(&self) -> Result<DesktopStore, EngineError> {
        DesktopStore::open_existing(&self.db)
    }
}

#[derive(Args)]
pub(crate) struct MissionScope {
    #[command(flatten)]
    scope: Scope,
    #[arg(long)]
    mission: String,
}

#[derive(Subcommand)]
pub(crate) enum MissionCommand {
    /// Freeze ordered candidates and ask the Mission bot to propose the first iteration.
    Propose {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        title: String,
        #[arg(long)]
        overall: String,
        #[arg(long)]
        planner: String,
        #[arg(long = "plan-version", required = true)]
        candidates: Vec<u64>,
        #[arg(long, default_value_t = 1)]
        max_iterations: usize,
        #[arg(long, default_value_t = 300)]
        timeout_seconds: u64,
    },
    /// Approve exactly the current proposal edition with an operator rationale.
    Approve {
        #[command(flatten)]
        mission_scope: MissionScope,
        #[arg(long)]
        proposal_sha256: String,
        #[arg(long)]
        note: String,
    },
    /// Execute or resume the approved blinded trial and its Overall synthesis.
    Run(MissionScope),
    /// Ask for the next frozen candidate after an assessed unsuccessful criterion.
    Next(MissionScope),
    /// Read the project-scoped durable mission state and checkpoints.
    Status(MissionScope),
    /// Persist an operator stop and cancel a running mission through its monitor.
    Stop {
        #[command(flatten)]
        mission_scope: MissionScope,
        #[arg(long)]
        note: String,
    },
}

fn cancellation() -> (CancellationToken, tokio::task::JoinHandle<()>) {
    let token = CancellationToken::new();
    let signal = token.clone();
    let task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    (token, task)
}

pub(crate) async fn execute(
    command: MissionCommand,
    endpoint: Option<&str>,
) -> Result<(), EngineError> {
    let endpoint = endpoint.unwrap_or("http://127.0.0.1:11434");
    match command {
        MissionCommand::Propose {
            scope,
            title,
            overall,
            planner,
            candidates,
            max_iterations,
            timeout_seconds,
        } => {
            let store = scope.store()?;
            let id = mission::create(
                &store,
                &scope.project,
                NewMission {
                    title: &title,
                    overall: &overall,
                    planner: &planner,
                    candidates: &candidates,
                    max_iterations,
                    budget_seconds: timeout_seconds,
                },
            )?;
            let (token, signal) = cancellation();
            let result = mission::propose(&store, &scope.project, &id, endpoint, &token).await;
            signal.abort();
            match result {
                Ok(status) => crate::write_json(&status),
                Err(error) => {
                    let state = mission::status(&store, &scope.project, &id)?;
                    crate::write_json(&json!({"status":state,"proposal_error":error}))?;
                    Err(error)
                }
            }
        }
        MissionCommand::Approve {
            mission_scope: MissionScope { scope, mission },
            proposal_sha256,
            note,
        } => crate::write_json(&mission::approve(
            &scope.store()?,
            &scope.project,
            &mission,
            &proposal_sha256,
            &note,
        )?),
        MissionCommand::Next(MissionScope { scope, mission }) => {
            let (cancel, signal) = cancellation();
            let result =
                mission::propose(&scope.store()?, &scope.project, &mission, endpoint, &cancel)
                    .await;
            signal.abort();
            crate::write_json(&result?)
        }
        MissionCommand::Run(MissionScope { scope, mission }) => {
            let (cancel, signal) = cancellation();
            let result =
                mission::advance(&scope.store()?, &scope.project, &mission, endpoint, &cancel)
                    .await;
            signal.abort();
            crate::write_json(&result?)
        }
        MissionCommand::Status(MissionScope { scope, mission }) => {
            crate::write_json(&mission::status(&scope.store()?, &scope.project, &mission)?)
        }
        MissionCommand::Stop {
            mission_scope: MissionScope { scope, mission },
            note,
        } => crate::write_json(&mission::stop(
            &scope.store()?,
            &scope.project,
            &mission,
            &note,
        )?),
    }
}
