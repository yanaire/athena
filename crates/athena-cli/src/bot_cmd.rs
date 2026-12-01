//! Operator-directed bot dispatch backed by the native journal and managed project store.
use super::{read_prompt, write_json, ConfiguredProvider};
use athena_core::EngineError;
use athena_runtime::{
    engineering::bot::Access, run_bot, run_engineering_bot, BotRunInput, CancellationToken, Limits,
};
use athena_storage::{BotDispatch, BotDraft, BotRole, DesktopStore};
use clap::{Args, Subcommand};
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

#[derive(Args)]
pub(super) struct ProjectArgs {
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

#[derive(Args)]
pub(super) struct SessionArgs {
    #[command(flatten)]
    scope: ProjectArgs,
    #[arg(long)]
    session: String,
}

#[derive(Args)]
pub(super) struct ProfileArgs {
    #[arg(long)]
    name: String,
    #[arg(long)]
    role: BotRole,
    #[arg(long, default_value = "")]
    instructions: String,
}

impl ProfileArgs {
    fn draft(&self, enabled: bool) -> BotDraft<'_> {
        BotDraft {
            name: &self.name,
            role: self.role,
            instructions: &self.instructions,
            enabled,
        }
    }
}

#[derive(Subcommand)]
pub(super) enum BotCommand {
    /// Create a managed conversation in the selected project.
    Session {
        #[command(flatten)]
        scope: ProjectArgs,
        #[arg(long)]
        name: String,
    },
    /// List the current profiles and stable IDs in one project.
    List {
        #[command(flatten)]
        scope: ProjectArgs,
    },
    /// Register a new stable bot ID with its first profile revision.
    Create {
        #[command(flatten)]
        scope: ProjectArgs,
        #[command(flatten)]
        profile: ProfileArgs,
        #[arg(long)]
        bot: Option<String>,
    },
    /// Replace a profile using its current revision. Pass --disabled to disable it.
    Revise {
        #[command(flatten)]
        scope: ProjectArgs,
        #[command(flatten)]
        profile: ProfileArgs,
        #[arg(long)]
        bot: String,
        #[arg(long)]
        revision: i64,
        #[arg(long)]
        disabled: bool,
    },
    /// Read or replace this bot's project-scoped memory note.
    Memory {
        #[command(flatten)]
        scope: ProjectArgs,
        #[arg(long)]
        bot: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Deliver an operator task by stable bot ID, optionally attaching a completed peer run.
    Dispatch {
        #[command(flatten)]
        scope: SessionArgs,
        #[arg(long)]
        bot: String,
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        source_run: Option<String>,
    },
    /// List this bot's directed deliveries after a cursor.
    Inbox {
        #[command(flatten)]
        scope: SessionArgs,
        #[arg(long)]
        bot: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
    },
    /// Execute a pending delivery using its pinned profile and return the run receipt.
    Run {
        #[command(flatten)]
        scope: SessionArgs,
        #[arg(long)]
        task: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        no_tools: bool,
        #[arg(long, default_value_t = 120)]
        timeout_seconds: u64,
        #[arg(long, default_value_t = 4)]
        max_rounds: usize,
        #[arg(long)]
        max_tokens: Option<u64>,
        /// Approve one exact engineering invocation for a local Ollama bot.
        #[arg(long, conflicts_with = "no_tools")]
        engineering_approval: Option<PathBuf>,
    },
    /// Read a directed run receipt in its assigned conversation.
    Inspect {
        #[command(flatten)]
        scope: SessionArgs,
        #[arg(long)]
        run: String,
    },
}

impl ProjectArgs {
    fn open(&self) -> Result<DesktopStore, EngineError> {
        DesktopStore::open(&self.db, None)
    }
}

pub(super) async fn execute(
    command: BotCommand,
    configure: impl FnOnce() -> Result<ConfiguredProvider, EngineError>,
) -> Result<(), EngineError> {
    match command {
        BotCommand::Session { scope, name } => write_json(&scope.open()?.create_session(
            &scope.project,
            &Uuid::new_v4().to_string(),
            &name,
        )?),
        BotCommand::List { scope } => write_json(&scope.open()?.bots(&scope.project)?),
        BotCommand::Create {
            scope,
            profile,
            bot,
        } => {
            let id = bot.unwrap_or_else(|| Uuid::new_v4().to_string());
            write_json(
                &scope
                    .open()?
                    .create_bot(&scope.project, &id, profile.draft(true))?,
            )
        }
        BotCommand::Revise {
            scope,
            profile,
            bot,
            revision,
            disabled,
        } => write_json(&scope.open()?.revise_bot(
            &scope.project,
            &bot,
            revision,
            profile.draft(!disabled),
        )?),
        BotCommand::Memory { scope, bot, note } => {
            let store = scope.open()?;
            if let Some(note) = note {
                store.set_bot_memory(&scope.project, &bot, &note)?;
            }
            write_json(&store.bot_memory(&scope.project, &bot)?)
        }
        BotCommand::Dispatch {
            scope,
            bot,
            prompt,
            source_run,
        } => {
            let prompt = read_prompt(prompt, 16 * 1024)?;
            write_json(&scope.scope.open()?.dispatch_bot(BotDispatch {
                project: &scope.scope.project,
                session: &scope.session,
                bot: &bot,
                task: &Uuid::new_v4().to_string(),
                body: &prompt,
                source_run: source_run.as_deref(),
            })?)
        }
        BotCommand::Inbox { scope, bot, after } => write_json(&scope.scope.open()?.bot_inbox(
            &scope.scope.project,
            &scope.session,
            &bot,
            after,
        )?),
        BotCommand::Run {
            scope,
            task,
            model,
            no_tools,
            timeout_seconds,
            max_rounds,
            max_tokens,
            engineering_approval,
        } => {
            if !(1..=3600).contains(&timeout_seconds)
                || !(1..=16).contains(&max_rounds)
                || max_tokens == Some(0)
            {
                return Err(EngineError::new(
                    "invalid_limits",
                    "Use 1–3600 seconds, 1–16 rounds, and a positive token budget.",
                ));
            }
            let store = scope.scope.open()?;
            let provider = configure()?;
            let approval = engineering_approval
                .as_deref()
                .map(super::plugin_cmd::BotApproval::open)
                .transpose()?;
            if approval.is_some() && !matches!(provider, ConfiguredProvider::Ollama(_)) {
                return Err(EngineError::new(
                    "engineering_local_provider",
                    "Engineering bot results require a local Ollama provider.",
                ));
            }
            let run_id = Uuid::new_v4().to_string();
            let cancel = CancellationToken::new();
            let signal_cancel = cancel.clone();
            let signal = tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    signal_cancel.cancel();
                }
            });
            let input = BotRunInput {
                project: &scope.scope.project,
                session: &scope.session,
                run: &run_id,
                task: &task,
                model: &model,
            };
            let limits = Limits {
                timeout: Duration::from_secs(timeout_seconds),
                max_rounds,
                max_tokens,
                tools_enabled: !no_tools,
                ..Limits::default()
            };
            let result = if let Some(approver) = &approval {
                run_engineering_bot(
                    Access {
                        store: &store,
                        project: input.project,
                        approver,
                    },
                    provider.adapter(),
                    input,
                    &limits,
                    cancel,
                    |_| {},
                )
                .await
            } else {
                run_bot(&store, provider.adapter(), input, &limits, cancel, |_| {}).await
            };
            signal.abort();
            result?;
            write_json(&store.bot_run(&scope.scope.project, &scope.session, &run_id)?)
        }
        BotCommand::Inspect { scope, run } => {
            let store = scope.scope.open()?;
            store.recover_session(&scope.scope.project, &scope.session)?;
            write_json(&store.bot_run(&scope.scope.project, &scope.session, &run)?)
        }
    }
}
