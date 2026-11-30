//! Operator interface for the same engineering authority used by native IPC.
use super::{engineering_cmd::cancellable, write_json};
use athena_core::{
    engineering::{ExecutionRequest, ExecutionStatus, Invocation, PluginPin},
    EngineError,
};
use athena_runtime::engineering::{self, bot::Approver, ApprovalPreview, Preparation};
use athena_storage::DesktopStore;
use athena_tooling::plugins::InstallSource;
use clap::{Args, Subcommand};
use serde_json::json;
use std::{
    fs::File,
    future::Future,
    io::Read,
    path::{Path, PathBuf},
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
};

/// A headless operator approves one exact request before starting the local bot.
pub(super) struct BotApproval {
    request: Invocation,
    used: AtomicBool,
}

impl BotApproval {
    pub fn open(path: &Path) -> Result<Self, EngineError> {
        Ok(Self {
            request: read_request(path)?,
            used: AtomicBool::new(false),
        })
    }
}

impl Approver for BotApproval {
    fn confirm(
        &self,
        preview: ApprovalPreview<'_>,
    ) -> Pin<Box<dyn Future<Output = Result<(), EngineError>> + Send + '_>> {
        let proposed = &preview.request.invocation;
        let agrees = self.request.plugin == proposed.plugin
            && self.request.tool_id == proposed.tool_id
            && self.request.parameters == proposed.parameters
            && self.request.inputs == proposed.inputs
            && self
                .request
                .timeout_ms
                .is_none_or(|limit| preview.timeout_ms <= limit);
        Box::pin(async move {
            if agrees && !self.used.swap(true, Ordering::AcqRel) {
                Ok(())
            } else {
                Err(EngineError::new(
                    "engineering_approval_changed",
                    "The bot request differs from the unused operator-approved invocation.",
                ))
            }
        })
    }
}

#[derive(Args)]
pub(super) struct Scope {
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

impl Scope {
    fn open(&self) -> Result<DesktopStore, EngineError> {
        let store = DesktopStore::open_existing(&self.db)?;
        store.require_project(&self.project)?;
        Ok(store)
    }
}

#[derive(Subcommand)]
pub(super) enum PluginCommand {
    /// Print the Rust-generated engineering contract.
    Schema,
    /// Discover first-party plugins and their actual workspace state.
    List {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        query: Option<String>,
    },
    /// Prepare a pinned Python environment or register an approved local executable.
    Install {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        python: Option<PathBuf>,
        #[arg(long, conflicts_with = "python")]
        executable: Option<PathBuf>,
        #[arg(long)]
        approve_install: bool,
    },
    /// Enable or disable a pinned release in a project, using its current policy revision.
    Configure {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        sha256: String,
        #[arg(long, default_value_t = 0)]
        revision: u64,
        #[arg(long, action = clap::ArgAction::Set)]
        enabled: bool,
    },
    /// Remove this release's environment shared by the workspace.
    Remove {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        confirm_remove: bool,
    },
    /// Inspect an exact invocation, or execute it with explicit local approval.
    Run {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        session: String,
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        approve_local_process: bool,
    },
    /// Restore the most recent engineering executions in this conversation.
    Status {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        session: String,
    },
}

fn pin(
    store: &DesktopStore,
    scope: &Scope,
    plugin: &str,
    sha256: String,
) -> Result<PluginPin, EngineError> {
    let mut pin = engineering::inspect(store, &scope.project, plugin)?
        .manifest
        .plugin;
    pin.sha256 = sha256;
    Ok(pin)
}

pub(super) fn read_request<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, EngineError> {
    let invalid = || {
        EngineError::new(
            "engineering_invalid_request",
            "Use a local JSON invocation smaller than 64 KiB.",
        )
    };
    if !path.symlink_metadata().map_err(|_| invalid())?.is_file() {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| invalid())?
        .take(65_537)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > 65_536 {
        return Err(invalid());
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

pub(super) async fn execute(command: PluginCommand) -> Result<(), EngineError> {
    match command {
        PluginCommand::Schema => write_json(&athena_core::engineering::schema()),
        PluginCommand::List { scope, query } => write_json(&engineering::list(
            &scope.open()?,
            &scope.project,
            query.as_deref(),
        )?),
        PluginCommand::Install {
            scope,
            plugin,
            python,
            executable,
            approve_install,
        } => {
            if !approve_install {
                return Err(EngineError::new(
                    "engineering_install_approval",
                    "Approve preparing the pinned environment or registering the installed executable.",
                ));
            }
            let store = scope.open()?;
            let result = cancellable(|cancel| async move {
                let source = match (python.as_deref(), executable.as_deref()) {
                    (Some(python), _) => InstallSource::Python(python),
                    (_, Some(program)) => InstallSource::Executable(program),
                    _ => InstallSource::Discover,
                };
                engineering::install(&store, &scope.project, &plugin, source, &cancel).await
            })
            .await?;
            write_json(&result)
        }
        PluginCommand::Configure {
            scope,
            plugin,
            sha256,
            revision,
            enabled,
        } => {
            let store = scope.open()?;
            let pin = pin(&store, &scope, &plugin, sha256)?;
            write_json(&engineering::configure(
                &store,
                &scope.project,
                &pin,
                revision,
                enabled,
            )?)
        }
        PluginCommand::Remove {
            scope,
            plugin,
            sha256,
            confirm_remove,
        } => {
            if !confirm_remove {
                return Err(EngineError::new(
                    "engineering_remove_approval",
                    "Confirm removal of the environment shared by the workspace.",
                ));
            }
            let store = scope.open()?;
            let pin = pin(&store, &scope, &plugin, sha256)?;
            write_json(&json!({"removed":engineering::remove(&store,&scope.project,&pin)?}))
        }
        PluginCommand::Run {
            scope,
            session,
            request,
            approve_local_process,
        } => {
            let store = scope.open()?;
            let invocation: Invocation = read_request(&request)?;
            let run = uuid::Uuid::new_v4().to_string();
            let request = ExecutionRequest {
                project_id: scope.project,
                session_id: session.clone(),
                run_id: run.clone(),
                bot_id: None,
                invocation,
            };
            let prepared = match engineering::prepare(&store, request)? {
                Preparation::Recorded(result) => return write_json(&result),
                Preparation::Approval(prepared) => prepared,
            };
            if !approve_local_process {
                return write_json(
                    &json!({"status":"approval_required","approval":prepared.preview()}),
                );
            }
            let approval = prepared.approve();
            store
                .journal()
                .begin_run(&session, &run, "Run the approved engineering tool")?;
            let workspace = &store;
            let output = cancellable(|cancel| async move {
                engineering::execute(workspace, *prepared, approval, &cancel).await
            })
            .await;
            let transition = match &output {
                Ok(result) if result.status == ExecutionStatus::Completed => {
                    store.journal().complete(
                        &session,
                        &run,
                        &[],
                        &json!({"workflowReceipt":{"editions":result.files}}),
                    )
                }
                result => {
                    let (kind, code) = match result {
                        Ok(result) if result.status == ExecutionStatus::Cancelled => {
                            ("run.cancelled", "cancelled")
                        }
                        Ok(result) => (
                            "run.failed",
                            result.error_code.as_deref().unwrap_or("engineering_failed"),
                        ),
                        Err(error) if error.code == "cancelled" => ("run.cancelled", error.code),
                        Err(error) => ("run.failed", error.code),
                    };
                    store
                        .journal()
                        .finish(&session, &run, kind, &json!({"code":code}))
                }
            };
            transition?;
            write_json(&output?)
        }
        PluginCommand::Status { scope, session } => write_json(
            &scope
                .open()?
                .engineering_executions(&scope.project, &session)?,
        ),
    }
}
