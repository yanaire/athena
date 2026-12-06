//! CLI host for durable research waves backed by a local Ollama model.
use athena_core::{network::NetworkPolicy, EngineError};
use athena_providers::{ConfiguredProvider, Ollama, ProviderKind};
use athena_research::{
    autonomous::{
        events::replay_research_events,
        study::{
            can_advance,
            state::{Limits, Stage, Status, Study},
            Runner,
        },
        tool_discovery::{registered_tools, ResearchToolCatalog, ToolSearchQuery},
    },
    intelligence::live::LiveClient,
};
use athena_runtime::{
    chat_tools::{
        approval::{ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision},
        Access, Capabilities,
    },
    CancellationToken,
};
use athena_storage::DesktopStore;
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    num::NonZeroU32,
    path::PathBuf,
    sync::Arc,
};

#[derive(Args)]
pub(super) struct Scope {
    /// Native database in a private local directory.
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
    #[arg(long)]
    session: String,
}

#[derive(Args)]
pub(super) struct RunOptions {
    /// Send the study's generated search terms to public literature services.
    #[arg(long)]
    approve_public_queries: bool,
    /// Run Athena's local Python computation on synthetic data.
    #[arg(long)]
    approve_local_python: bool,
    /// Pause at a checkpoint after this many waves in the current invocation.
    #[arg(long)]
    pause_after: Option<NonZeroU32>,
}

impl RunOptions {
    fn authorize(&self) -> Result<(), EngineError> {
        if !self.approve_public_queries || !self.approve_local_python {
            return Err(EngineError::new(
                "study_approval_required",
                "Pass --approve-public-queries and --approve-local-python to advance the study.",
            ));
        }
        Ok(())
    }
}

#[derive(Subcommand)]
pub(super) enum StudyCommand {
    /// Start a study. A new database is initialized with the supplied project and session.
    Start {
        #[command(flatten)]
        scope: Scope,
        /// Exact local model tag from `athena-native models`.
        #[arg(long)]
        model: String,
        #[arg(long)]
        goal: String,
        #[command(flatten)]
        options: RunOptions,
    },
    /// Continue from a committed checkpoint using the same Ollama endpoint.
    Resume {
        #[command(flatten)]
        scope: Scope,
        #[command(flatten)]
        options: RunOptions,
    },
    /// Inspect durable status and artifact receipts without launching a task.
    Status {
        #[command(flatten)]
        scope: Scope,
    },
    /// List research tool summaries or inspect one exact descriptor.
    Tools {
        #[command(flatten)]
        scope: Scope,
        /// Return recommendations for this research goal.
        #[arg(long)]
        goal: Option<String>,
        /// Return the full descriptor for this exact tool name, overriding --goal.
        #[arg(long)]
        inspect: Option<String>,
    },
    /// Replay persisted research events for this conversation.
    Events {
        #[command(flatten)]
        scope: Scope,
        /// Return events with journal sequence numbers strictly after this cursor.
        #[arg(long, default_value_t = 0)]
        after_seq: u64,
    },
}

impl Scope {
    fn open_for_start(&self) -> Result<DesktopStore, EngineError> {
        let fresh = !self.db.try_exists().map_err(|_| {
            EngineError::new("storage_path", "Could not inspect the study database path.")
        })?;
        let store = DesktopStore::open(&self.db, None)?;
        if fresh {
            store.create_project_with_setup(
                &self.project,
                &self.project,
                None,
                Some((&self.session, &self.session)),
            )?;
        }
        Ok(store)
    }

    fn load(&self, store: &DesktopStore) -> Result<Study, EngineError> {
        Study::load(store, &self.project, &self.session)?.ok_or_else(|| {
            EngineError::new(
                "study_not_found",
                "This conversation has no autonomous study.",
            )
        })
    }
}

fn ollama(endpoint: Option<&str>) -> Result<Ollama, EngineError> {
    match ConfiguredProvider::new(ProviderKind::Ollama, endpoint, None, None)? {
        ConfiguredProvider::Ollama(provider) => Ok(provider),
        _ => Err(EngineError::new(
            "invalid_provider",
            "Autonomous studies require local Ollama.",
        )),
    }
}

fn binding(provider: &Ollama) -> String {
    format!("ollama@{}", provider.endpoint())
}

async fn require_model(provider: &Ollama, model: &str) -> Result<(), EngineError> {
    if !provider.models().await?.iter().any(|name| name == model) {
        return Err(EngineError::new(
            "unknown_model",
            "Select an exact model tag from the Ollama catalog.",
        ));
    }
    let capabilities = provider.capabilities(model).await?;
    if !capabilities.streaming || !capabilities.token_usage {
        return Err(EngineError::new(
            "unsupported_model",
            "Select a local Ollama completion model that reports token usage.",
        ));
    }
    Ok(())
}

fn progress(study: &Study) -> Value {
    json!({
        "status": study.status, "active": study.active, "attempt": study.attempt(),
        "tasks_committed": study.tasks.len(), "tokens_used": study.tokens_used,
        "experiments_used": study.experiments_used, "remaining_seconds": study.remaining_seconds(),
        "reason": study.reason,
    })
}

fn print_progress(value: &impl Serialize) -> Result<(), EngineError> {
    let mut stderr = io::stderr().lock();
    serde_json::to_writer(&mut stderr, value)
        .map_err(|_| EngineError::new("output_failed", "Could not write study progress."))?;
    stderr
        .write_all(b"\n")
        .map_err(|_| EngineError::new("output_failed", "Could not write study progress."))
}

fn summary(study: &Study) -> Value {
    let mut value = progress(study);
    value["project"] = json!(study.project());
    value["session"] = json!(study.session());
    value["model"] = json!(study.model);
    value["limits"] = json!(study.limits);
    value["tasks"] = json!(study
        .tasks
        .iter()
        .map(|task| {
            let mut entry = json!({"stage": task.stage, "attempt": task.attempt});
            if let Some(failure) = task.output.get("failure") {
                entry["failure"] = failure.clone();
            } else if task.stage == Stage::Verify {
                entry["verification"] = task.output.clone();
            }
            entry
        })
        .collect::<Vec<_>>());
    value["artifacts"] = json!(study
        .tasks
        .iter()
        .flat_map(|task| &task.artifacts)
        .collect::<Vec<_>>());
    value
}

struct LocalPythonApproval;

impl ApprovalBroker for LocalPythonApproval {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            let decision = if matches!(
                request.tool.as_str(),
                "study_python_classification" | "study_python_verification"
            ) {
                print_progress(
                    &json!({"approved_tool": request.tool, "arguments": request.arguments}),
                )?;
                Decision::Approve
            } else {
                Decision::Deny
            };
            Ok(decision)
        })
    }
}

struct DiscoveryApproval;

impl ApprovalBroker for DiscoveryApproval {
    fn decide<'a>(&'a self, _: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async { Ok(Decision::Deny) })
    }
}

fn tool_discovery(
    scope: &Scope,
    goal: Option<&str>,
    inspect: Option<&str>,
) -> Result<Value, EngineError> {
    let store = DesktopStore::open_existing(&scope.db)?;
    let tools = registered_tools(
        &store,
        &scope.project,
        &scope.session,
        Capabilities {
            attachment: None,
            approval: Arc::new(DiscoveryApproval),
            browser: None,
            freecad: false,
        },
    )?;
    let catalog = ResearchToolCatalog::new(
        Access {
            store: &store,
            project: &scope.project,
            tools: &tools,
        },
        &scope.session,
        &[],
        None,
    )?;
    let value = match (inspect, goal.filter(|g| !g.trim().is_empty())) {
        (Some(name), _) => serde_json::to_value(catalog.inspect(name)?),
        (None, Some(goal)) => serde_json::to_value(catalog.recommend_for_goal(goal)),
        (None, None) => serde_json::to_value(catalog.search(&ToolSearchQuery::default())),
    };
    value.map_err(|_| EngineError::new("output_failed", "Could not encode tool discovery."))
}

async fn run(
    store: &DesktopStore,
    provider: &Ollama,
    literature: &LiveClient,
    mut study: Study,
    options: &RunOptions,
) -> Result<(), EngineError> {
    options.authorize()?;
    let session = study.session().to_owned();
    let run_id = uuid::Uuid::new_v4().to_string();
    store.journal().begin_study_resume(&session, &run_id)?;
    let cancel = CancellationToken::new();
    let ctrl_c = cancel.clone();
    let signal = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c.cancel();
        }
    });
    let runner = Runner {
        store,
        provider,
        literature,
        run_id: &run_id,
        approval: Arc::new(LocalPythonApproval),
        blobs: None,
        observe_tool: &|event| {
            let _ = print_progress(event);
        },
    };
    let outcome = async {
        if study.status != Status::Ready {
            if study.active.is_empty() {
                study.resume(store)?;
            } else {
                study.resume_interrupted(store)?;
            }
        }
        let mut waves = 0;
        while can_advance(&study) {
            if cancel.is_cancelled() {
                study.cancel(store)?;
                return Err(athena_research::autonomous::study::cancelled());
            }
            runner
                .advance(
                    &mut study,
                    &cancel,
                    |queries| async move {
                        print_progress(&json!({"approved_public_queries": queries}))
                    },
                    |study| {
                        let _ = print_progress(&progress(study));
                    },
                )
                .await?;
            waves += 1;
            if can_advance(&study)
                && options
                    .pause_after
                    .is_some_and(|limit| limit.get() == waves)
            {
                study.pause(store)?;
            }
        }
        Ok::<_, EngineError>(())
    }
    .await;
    signal.abort();
    let outcome = outcome.and_then(|()| {
        if study.status == Status::Blocked {
            Err(EngineError::new(
                "study_blocked",
                study.reason.clone().unwrap_or_default(),
            ))
        } else {
            Ok(())
        }
    });
    match &outcome {
        Ok(()) => {
            store
                .journal()
                .complete(&session, &run_id, &[], &json!({"status":study.status}))?;
        }
        Err(error) => {
            let kind = if error.code == "cancelled" {
                "run.cancelled"
            } else {
                "run.failed"
            };
            store
                .journal()
                .finish(&session, &run_id, kind, &json!({"code":error.code}))?;
        }
    }
    super::write_json(&summary(&study))?;
    outcome
}

pub(super) async fn execute(
    command: StudyCommand,
    endpoint: Option<&str>,
) -> Result<(), EngineError> {
    match command {
        StudyCommand::Start {
            scope,
            goal,
            model,
            options,
        } => {
            options.authorize()?;
            let provider = ollama(endpoint)?;
            require_model(&provider, &model).await?;
            let literature = LiveClient::new(&NetworkPolicy::from_env()?)?;
            let store = scope.open_for_start()?;
            let study = Study::create(
                &store,
                &scope.project,
                &scope.session,
                &goal,
                &binding(&provider),
                &model,
                Limits::default(),
            )?;
            run(&store, &provider, &literature, study, &options).await
        }
        StudyCommand::Resume { scope, options } => {
            options.authorize()?;
            let store = DesktopStore::open_existing(&scope.db)?;
            let study = scope.load(&store)?;
            match study.status {
                Status::Ready | Status::Paused | Status::Blocked | Status::Running => {}
                _ => {
                    return Err(EngineError::new(
                        "invalid_study",
                        "A ready, paused, blocked, or interrupted study can resume.",
                    ))
                }
            }
            let provider = ollama(endpoint)?;
            if study.provider != binding(&provider) {
                return Err(EngineError::new(
                    "invalid_provider",
                    "Resume using the Ollama endpoint that started this study.",
                ));
            }
            require_model(&provider, &study.model).await?;
            let literature = LiveClient::new(&NetworkPolicy::from_env()?)?;
            run(&store, &provider, &literature, study, &options).await
        }
        StudyCommand::Status { scope } => {
            let store = DesktopStore::open_existing(&scope.db)?;
            super::write_json(&summary(&scope.load(&store)?))
        }
        StudyCommand::Tools {
            scope,
            goal,
            inspect,
        } => super::write_json(&tool_discovery(
            &scope,
            goal.as_deref(),
            inspect.as_deref(),
        )?),
        StudyCommand::Events { scope, after_seq } => {
            let store = DesktopStore::open_existing(&scope.db)?;
            super::write_json(&replay_research_events(
                &store,
                &scope.project,
                &scope.session,
                after_seq,
            )?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn discovery_reads_compact_summaries_and_exact_descriptors_in_scope() {
        let dir = tempfile::tempdir().unwrap();
        let mut scope = Scope {
            db: dir.path().join("private/native.db"),
            project: "p".into(),
            session: "study".into(),
        };
        assert!(tool_discovery(&scope, None, None).is_err());
        assert!(!scope.db.exists());
        let store = scope.open_for_start().unwrap();
        let summaries = tool_discovery(&scope, None, None).unwrap();
        let recommended = tool_discovery(&scope, Some("compare EMG RMS"), None).unwrap();
        for list in [summaries, recommended] {
            let rows = list.as_array().unwrap();
            assert!(rows.iter().any(|row| row["name"] == "study_signal_rms"));
            assert!(rows.iter().all(|row| row.get("definition").is_none()));
        }
        let name = athena_runtime::chat_tools::ngspice::NAME;
        let descriptor = tool_discovery(&scope, Some("compare EMG RMS"), Some(name)).unwrap();
        assert_eq!(
            descriptor["definition"]["parameters"],
            athena_runtime::chat_tools::ngspice::definition().parameters
        );
        assert_eq!(
            tool_discovery(&scope, None, Some("unregistered_tool"))
                .unwrap_err()
                .code,
            "research_tool_not_found"
        );
        drop(store);
        scope.project = "other".into();
        assert_eq!(
            tool_discovery(&scope, None, None).unwrap_err().code,
            "session_not_found"
        );
    }

    #[tokio::test]
    async fn events_accepts_an_exclusive_cursor_without_creating_a_missing_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("private/native.db");
        let command = crate::Cli::try_parse_from([
            "athena-native",
            "study",
            "events",
            "--db",
            db.to_str().unwrap(),
            "--project",
            "p",
            "--session",
            "study",
            "--after-seq",
            "7",
        ])
        .unwrap()
        .command;
        let crate::Command::Study {
            command: StudyCommand::Events { scope, after_seq },
        } = command
        else {
            panic!("Expected a study events command");
        };
        assert_eq!(after_seq, 7);
        assert!(execute(StudyCommand::Events { scope, after_seq }, None)
            .await
            .is_err());
        assert!(!db.exists());
    }

    #[test]
    fn advance_requires_both_explicit_approvals() {
        let command = crate::Cli::try_parse_from([
            "athena-native",
            "study",
            "resume",
            "--db",
            "native.db",
            "--project",
            "p",
            "--session",
            "study",
            "--approve-public-queries",
            "--pause-after",
            "2",
        ])
        .unwrap()
        .command;
        let crate::Command::Study {
            command: StudyCommand::Resume { mut options, .. },
        } = command
        else {
            panic!("Expected a study resume command");
        };
        assert_eq!(options.pause_after.unwrap().get(), 2);
        assert_eq!(
            options.authorize().unwrap_err().code,
            "study_approval_required"
        );
        options.approve_local_python = true;
        options.authorize().unwrap();
    }
}
