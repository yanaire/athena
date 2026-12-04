//! Standalone command-line host for the native runtime.
#![forbid(unsafe_code)]

mod bot_cmd;
mod engineering_cmd;
mod extension_cmd;
mod migration_cmd;
mod paper_cmd;
mod plugin_cmd;
mod research_cmd;
mod schedule_cmd;
mod study_cmd;
mod team_cmd;
mod tool_cmd;

use athena_core::{EngineError, Event};
use athena_providers::{ConfiguredProvider, ProviderKind};
use athena_runtime::{run, run_project, CancellationToken, Limits, RunInput};
use athena_storage::{DesktopStore, Store};
use clap::{
    builder::{PossibleValuesParser, TypedValueParser},
    Parser, Subcommand,
};
use serde::Serialize;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{sync_channel, TrySendError};
use std::time::Duration;
use uuid::Uuid;

#[derive(Parser)]
#[command(version, about = "Athena native research runtime")]
struct Cli {
    /// Provider protocol for model discovery and runs.
    #[arg(long, global = true, default_value = "ollama",
        value_parser = PossibleValuesParser::new(ProviderKind::NAMES.iter().copied()).try_map(|value: String| value.parse::<ProviderKind>()))]
    provider: ProviderKind,
    /// Explicit API base for Ollama, local, generic, or Azure Chat Completions.
    #[arg(long, global = true)]
    endpoint: Option<String>,
    /// Explicit environment variable containing the selected provider's API key.
    #[arg(long, global = true, value_name = "VAR")]
    api_key_env: Option<String>,
    /// HTTPS origin separately bound to a generic bearer token or Azure API key.
    #[arg(long, global = true, value_name = "HTTPS_ORIGIN")]
    api_key_origin: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List catalog model IDs returned by the configured provider.
    Models,
    /// Report protocol features and available model capability metadata.
    Capabilities {
        #[arg(long)]
        /// Model ID or, for Azure, your exact deployment name.
        model: String,
    },
    /// Stream durable JSON events for one new turn. Reads the prompt from stdin if omitted.
    Run {
        /// Dedicated native database. Use a private directory.
        #[arg(long)]
        db: PathBuf,
        /// Require an existing project conversation and enable its skill selections.
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        session: String,
        #[arg(long)]
        /// Model ID or, for Azure, your exact deployment name.
        model: String,
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        no_tools: bool,
        #[arg(long, default_value_t = 120)]
        timeout_seconds: u64,
        #[arg(long, default_value_t = 8)]
        max_rounds: usize,
        /// Stop after a turn if the provider-reported token ceiling is reached.
        #[arg(long)]
        max_tokens: Option<u64>,
    },
    /// Replay persisted events with sequence numbers strictly greater than the cursor.
    Replay {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        session: String,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Print JSON Schema for a native v1 event envelope.
    Schema,
    /// Run an explicitly approved local engineering measurement.
    Engineering {
        #[command(subcommand)]
        command: engineering_cmd::EngineeringCommand,
    },
    /// Discover and invoke version-pinned engineering plugins.
    Plugin {
        #[command(subcommand)]
        command: plugin_cmd::PluginCommand,
    },
    /// Manage project-scoped declarative packages and pinned research skills.
    Extension {
        #[command(subcommand)]
        command: extension_cmd::ExtensionCommand,
    },
    /// Create and check a rollback copy of a legacy Athena workspace database.
    Migration {
        #[command(subcommand)]
        command: migration_cmd::MigrationCommand,
    },
    /// Manage local project reminders processed by an open native desktop host.
    Schedule {
        #[command(subcommand)]
        command: schedule_cmd::ScheduleCommand,
    },
    /// Prepare and inspect native research artifacts.
    Research {
        #[command(subcommand)]
        command: research_cmd::ResearchCommand,
    },
    /// Register bots, deliver directed work and inspect run receipts.
    Bot {
        #[command(subcommand)]
        command: bot_cmd::BotCommand,
    },
    /// Read exact evidence editions and run bundled research tools.
    Tool {
        #[command(subcommand)]
        command: tool_cmd::ToolCommand,
    },
    #[command(hide = true)]
    InternalCsvMcp,
    /// Run a source-pinned local paper writing workflow.
    Paper {
        #[command(subcommand)]
        command: paper_cmd::PaperCommand,
    },
    /// Start, resume, or inspect a durable local research study.
    Study {
        #[command(subcommand)]
        command: study_cmd::StudyCommand,
    },
    /// Run Chief with a finite wave of explicitly selected project bots.
    Team {
        #[command(subcommand)]
        command: team_cmd::TeamCommand,
    },
}

fn output_failed() -> EngineError {
    EngineError::new("output_failed", "Could not write to standard output.")
}

fn write_json(value: &impl Serialize) -> Result<(), EngineError> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value).map_err(|_| output_failed())?;
    out.write_all(b"\n")
        .and_then(|_| out.flush())
        .map_err(|_| output_failed())
}

fn read_prompt(value: Option<String>, limit: usize) -> Result<String, EngineError> {
    let prompt = match value {
        Some(text) => text,
        None => {
            let mut input = String::new();
            io::stdin()
                .take(limit as u64 + 1)
                .read_to_string(&mut input)
                .map_err(|_| EngineError::new("invalid_input", "Expected a UTF-8 prompt."))?;
            input
        }
    };
    if prompt.len() > limit || prompt.trim().is_empty() {
        return Err(EngineError::new(
            "invalid_input",
            "Prompt is empty or exceeds the context budget.",
        ));
    }
    Ok(prompt)
}

async fn execute(cli: Cli) -> Result<(), EngineError> {
    // Keep the dispatcher small enough for the Windows debug main thread's 1 MiB stack.
    let configure = || {
        ConfiguredProvider::new(
            cli.provider,
            cli.endpoint.as_deref(),
            cli.api_key_env.as_deref(),
            cli.api_key_origin.as_deref(),
        )
    };
    match cli.command {
        Command::Schema => write_json(&schemars::schema_for!(Event)),
        Command::Paper { command } => {
            if !matches!(cli.provider, ProviderKind::Ollama)
                || cli.api_key_env.is_some()
                || cli.api_key_origin.is_some()
            {
                return Err(EngineError::new(
                    "invalid_provider",
                    "Paper writing uses a local Ollama model.",
                ));
            }
            Box::pin(paper_cmd::execute(command, cli.endpoint.as_deref())).await
        }
        Command::Study { command } => {
            if cli.provider != ProviderKind::Ollama
                || cli.api_key_env.is_some()
                || cli.api_key_origin.is_some()
            {
                return Err(EngineError::new(
                    "invalid_provider",
                    "Autonomous studies use an unauthenticated local Ollama model.",
                ));
            }
            Box::pin(study_cmd::execute(command, cli.endpoint.as_deref())).await
        }
        Command::Engineering { command } => Box::pin(engineering_cmd::execute(command)).await,
        Command::Plugin { command } => Box::pin(plugin_cmd::execute(command)).await,
        Command::Extension { command } => extension_cmd::execute(command),
        Command::Migration { command } => migration_cmd::execute(command),
        Command::Schedule { command } => schedule_cmd::execute(command),
        Command::Research { command } => {
            Box::pin(research_cmd::execute(command, cli.endpoint.as_deref())).await
        }
        Command::Bot { command } => Box::pin(bot_cmd::execute(command, configure)).await,
        Command::Team { command } => Box::pin(team_cmd::execute(command, configure)).await,
        Command::Tool { command } => Box::pin(tool_cmd::execute(command)).await,
        Command::InternalCsvMcp => {
            athena_tooling::serve_csv_worker(io::stdin().lock(), io::stdout().lock())
        }
        Command::Models => write_json(&Box::pin(configure()?.models()).await?),
        Command::Capabilities { model } => {
            write_json(&Box::pin(configure()?.capabilities(&model)).await?)
        }
        Command::Replay { db, session, after } => {
            let store = Store::open_existing(&db)?;
            let end = store.last_seq(&session)?;
            let mut cursor = after;
            while cursor < end {
                let page = store.replay_page(&session, cursor, 128)?;
                if page.is_empty() {
                    return Err(EngineError::new(
                        "replay_gap",
                        "Session history ends before its recorded cursor.",
                    ));
                }
                for event in page {
                    write_json(&event)?;
                    cursor = event.seq;
                    if cursor == end {
                        break;
                    }
                }
            }
            Ok(())
        }
        Command::Run {
            db,
            project,
            session,
            model,
            prompt,
            no_tools,
            timeout_seconds,
            max_rounds,
            max_tokens,
        } => {
            if !(1..=3600).contains(&timeout_seconds)
                || !(1..=64).contains(&max_rounds)
                || max_tokens == Some(0)
            {
                return Err(EngineError::new(
                    "invalid_limits",
                    "Use 1–3600 seconds, 1–64 rounds, and a positive token budget.",
                ));
            }
            let limits = Limits {
                timeout: Duration::from_secs(timeout_seconds),
                max_rounds,
                max_tokens,
                tools_enabled: !no_tools,
                ..Limits::default()
            };
            let prompt = read_prompt(prompt, limits.max_context_bytes)?;
            let provider = configure()?;
            let desktop = project
                .as_ref()
                .map(|_| DesktopStore::open_existing(&db))
                .transpose()?;
            let cancel = CancellationToken::new();
            let signal_cancel = cancel.clone();
            let signal = tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    signal_cancel.cancel();
                }
            });
            let run_id = Uuid::new_v4().to_string();
            // A pipe with a live reader can block an OS write indefinitely. Keep
            // those writes off Tokio's execution thread so cancellation still runs.
            let (events, pending) = sync_channel::<Event>(64);
            let (flushed, flush_result) = tokio::sync::oneshot::channel();
            let writer_cancel = cancel.clone();
            std::thread::Builder::new()
                .name("athena-output".into())
                .spawn(move || {
                    let result = pending.into_iter().try_for_each(|event| write_json(&event));
                    if result.is_err() {
                        writer_cancel.cancel();
                    }
                    let _ = flushed.send(result);
                })
                .map_err(|_| output_failed())?;
            let mut output_error = None;
            let input = RunInput {
                session: &session,
                run: &run_id,
                model: &model,
                prompt: &prompt,
            };
            let on_event = |event: &Event| {
                if output_error.is_none() {
                    if let Err(reason) = events.try_send(event.clone()) {
                        output_error = Some(match reason {
                            TrySendError::Full(_) => EngineError::new(
                                "output_backpressure",
                                "Output queue filled. Replay from the last received sequence.",
                            ),
                            TrySendError::Disconnected(_) => output_failed(),
                        });
                        cancel.cancel();
                    }
                }
            };
            let result = match (desktop.as_ref(), project.as_deref()) {
                (Some(desktop), Some(project)) => {
                    Box::pin(run_project(
                        desktop,
                        project,
                        provider.adapter(),
                        input,
                        &limits,
                        cancel.clone(),
                        on_event,
                    ))
                    .await
                }
                _ => {
                    Box::pin(run(
                        &Store::open(&db)?,
                        provider.adapter(),
                        input,
                        &limits,
                        cancel.clone(),
                        on_event,
                    ))
                    .await
                }
            };
            drop(events);
            let drain = tokio::time::timeout(Duration::from_secs(2), flush_result)
                .await
                .map_err(|_| {
                    EngineError::new(
                        "output_timeout",
                        "Output did not drain. Replay from the last received sequence.",
                    )
                })
                .and_then(|result| result.map_err(|_| output_failed()))
                .and_then(|result| result);
            signal.abort();
            if let Some(error) = output_error {
                return Err(error);
            }
            drain?;
            result
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match Box::pin(execute(Cli::parse())).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut stderr = io::stderr().lock();
            let _ = serde_json::to_writer(&mut stderr, &error);
            let _ = stderr.write_all(b"\n");
            ExitCode::FAILURE
        }
    }
}
