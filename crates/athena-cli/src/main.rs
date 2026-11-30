//! Standalone command-line host for the native runtime.
#![forbid(unsafe_code)]

mod bot_cmd;
mod engineering_cmd;
mod extension_cmd;
mod migration_cmd;
mod paper_cmd;
mod research_cmd;
mod schedule_cmd;
mod team_cmd;
mod tool_cmd;

use athena_core::{EngineError, Event, Provider};
use athena_providers::{
    Anthropic, BoundBearer, ChatCompletionsPreset, Gemini, Ollama, OpenAiCompatible,
    OpenAiResponses,
};
use athena_runtime::{run, run_project, CancellationToken, Limits, RunInput};
use athena_storage::{DesktopStore, Store};
use clap::{Parser, Subcommand, ValueEnum};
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
    #[arg(long, global = true, value_enum, default_value = "ollama")]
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

#[derive(Clone, Copy, ValueEnum)]
enum ProviderKind {
    Ollama,
    #[value(name = "openai-compatible")]
    OpenAiCompatible,
    #[value(name = "openai-chat-completions", alias = "openai")]
    OpenAiChatCompletions,
    #[value(name = "openai-responses")]
    OpenAiResponses,
    Azure,
    #[value(name = "openrouter")]
    OpenRouter,
    #[value(name = "deepseek")]
    DeepSeek,
    Xai,
    Groq,
    LlamaCpp,
    LmStudio,
    #[value(alias = "mlx")]
    MlxLm,
    Anthropic,
    Gemini,
}

enum ConfiguredProvider {
    Ollama(Ollama),
    OpenAiCompatible(OpenAiCompatible),
    OpenAiResponses(OpenAiResponses),
    Anthropic(Anthropic),
    Gemini(Gemini),
}

impl ConfiguredProvider {
    fn new(
        kind: ProviderKind,
        endpoint: Option<&str>,
        api_key_env: Option<&str>,
        api_key_origin: Option<&str>,
    ) -> Result<Self, EngineError> {
        let compatible = |preset: ChatCompletionsPreset| {
            let key = if preset.official_base().is_some() {
                if endpoint.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_endpoint",
                        "This provider uses its fixed official HTTPS API base",
                    ));
                }
                Some(read_key(api_key_env.ok_or_else(|| {
                    EngineError::new(
                        "invalid_credentials",
                        "Choose the provider API key explicitly with --api-key-env",
                    )
                })?)?)
            } else {
                if api_key_env.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Local Chat Completions providers use unauthenticated loopback HTTP",
                    ));
                }
                None
            };
            OpenAiCompatible::for_preset(preset, endpoint, key.as_deref())
                .map(Self::OpenAiCompatible)
        };
        match kind {
            ProviderKind::Ollama => {
                if api_key_env.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "The Ollama provider uses local unauthenticated HTTP",
                    ));
                }
                Ok(Self::Ollama(Ollama::new(
                    endpoint.unwrap_or("http://127.0.0.1:11434"),
                )?))
            }
            ProviderKind::OpenAiCompatible => {
                let endpoint = endpoint.ok_or_else(|| {
                    EngineError::new(
                        "invalid_endpoint",
                        "Specify the Chat Completions API base with --endpoint",
                    )
                })?;
                if api_key_env.is_some() != api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Provide both --api-key-env and --api-key-origin to authorize a compatible bearer token.",
                    ));
                }
                let token = api_key_env.map(read_key).transpose()?;
                let bearer = api_key_origin
                    .zip(token.as_deref())
                    .map(|(origin, token)| BoundBearer { origin, token });
                Ok(Self::OpenAiCompatible(OpenAiCompatible::new(
                    endpoint, bearer,
                )?))
            }
            ProviderKind::OpenAiChatCompletions => compatible(ChatCompletionsPreset::OpenAi),
            ProviderKind::Azure => {
                let endpoint = endpoint.ok_or_else(|| {
                    EngineError::new(
                        "invalid_endpoint",
                        "Specify the Azure resource origin or /openai/v1 base with --endpoint",
                    )
                })?;
                let Some((key_env, origin)) = api_key_env.zip(api_key_origin) else {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Provide --api-key-env and --api-key-origin for the Azure resource API key",
                    ));
                };
                OpenAiCompatible::for_azure(endpoint, origin, &read_key(key_env)?)
                    .map(Self::OpenAiCompatible)
            }
            ProviderKind::OpenRouter => compatible(ChatCompletionsPreset::OpenRouter),
            ProviderKind::DeepSeek => compatible(ChatCompletionsPreset::DeepSeek),
            ProviderKind::Xai => compatible(ChatCompletionsPreset::Xai),
            ProviderKind::Groq => compatible(ChatCompletionsPreset::Groq),
            ProviderKind::LlamaCpp => compatible(ChatCompletionsPreset::LlamaCpp),
            ProviderKind::LmStudio => compatible(ChatCompletionsPreset::LmStudio),
            ProviderKind::MlxLm => compatible(ChatCompletionsPreset::MlxLm),
            ProviderKind::Anthropic | ProviderKind::Gemini | ProviderKind::OpenAiResponses => {
                if endpoint.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_endpoint",
                        "This provider's API key is bound to its built-in official origin.",
                    ));
                }
                let key = read_key(api_key_env.ok_or_else(|| {
                    EngineError::new(
                        "invalid_credentials",
                        "Choose the provider API key explicitly with --api-key-env.",
                    )
                })?)?;
                match kind {
                    ProviderKind::Anthropic => Anthropic::new(&key).map(Self::Anthropic),
                    ProviderKind::Gemini => Gemini::new(&key).map(Self::Gemini),
                    ProviderKind::OpenAiResponses => {
                        OpenAiResponses::new(&key).map(Self::OpenAiResponses)
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    fn adapter(&self) -> &dyn Provider {
        match self {
            Self::Ollama(provider) => provider,
            Self::OpenAiCompatible(provider) => provider,
            Self::OpenAiResponses(provider) => provider,
            Self::Anthropic(provider) => provider,
            Self::Gemini(provider) => provider,
        }
    }
}

fn read_key(name: &str) -> Result<String, EngineError> {
    std::env::var(name).map_err(|_| {
        EngineError::new(
            "invalid_credentials",
            "The selected API key variable is missing or invalid.",
        )
    })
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
            paper_cmd::execute(command, cli.endpoint.as_deref()).await
        }
        Command::Engineering { command } => engineering_cmd::execute(command).await,
        Command::Extension { command } => extension_cmd::execute(command),
        Command::Migration { command } => migration_cmd::execute(command),
        Command::Schedule { command } => schedule_cmd::execute(command),
        Command::Research { command } => {
            research_cmd::execute(command, cli.endpoint.as_deref()).await
        }
        Command::Bot { command } => bot_cmd::execute(command, configure).await,
        Command::Team { command } => team_cmd::execute(command, configure).await,
        Command::Tool { command } => tool_cmd::execute(command).await,
        Command::InternalCsvMcp => {
            athena_tooling::serve_csv_worker(io::stdin().lock(), io::stdout().lock())
        }
        Command::Models => match configure()? {
            ConfiguredProvider::Ollama(provider) => write_json(&provider.models().await?),
            ConfiguredProvider::OpenAiCompatible(provider) => write_json(&provider.models().await?),
            ConfiguredProvider::OpenAiResponses(provider) => write_json(&provider.models().await?),
            ConfiguredProvider::Anthropic(provider) => write_json(&provider.models().await?),
            ConfiguredProvider::Gemini(provider) => write_json(&provider.models().await?),
        },
        Command::Capabilities { model } => match configure()? {
            ConfiguredProvider::Ollama(provider) => {
                write_json(&provider.capabilities(&model).await?)
            }
            ConfiguredProvider::OpenAiCompatible(provider) => {
                write_json(&provider.capabilities(&model)?)
            }
            ConfiguredProvider::OpenAiResponses(provider) => {
                write_json(&provider.capabilities(&model)?)
            }
            ConfiguredProvider::Anthropic(provider) => write_json(&provider.capabilities(&model)?),
            ConfiguredProvider::Gemini(provider) => write_json(&provider.capabilities(&model)?),
        },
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
                    run_project(
                        desktop,
                        project,
                        provider.adapter(),
                        input,
                        &limits,
                        cancel.clone(),
                        on_event,
                    )
                    .await
                }
                _ => {
                    run(
                        &Store::open(&db)?,
                        provider.adapter(),
                        input,
                        &limits,
                        cancel.clone(),
                        on_event,
                    )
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
    match execute(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut stderr = io::stderr().lock();
            let _ = serde_json::to_writer(&mut stderr, &error);
            let _ = stderr.write_all(b"\n");
            ExitCode::FAILURE
        }
    }
}
