//! Operator-approved input editions and the bundled native research tool worker.
mod code_mode;
mod http_mcp;

use super::write_json;
use athena_core::EngineError;
use athena_runtime::CancellationToken;
use athena_storage::{publication::Receipt, DesktopStore};
use athena_tooling::{
    calculate_csv, csv_catalog, pinned_text, read_contract, run_analysis, AnalysisJob, Edition,
    Language,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use std::{
    fs::{symlink_metadata, File},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_IMPORT: usize = 1 << 20;

#[derive(Args)]
pub(super) struct Scope {
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

impl Scope {
    fn open(&self) -> Result<DesktopStore, EngineError> {
        DesktopStore::open(&self.db, None)
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Format {
    Csv,
    Plain,
    Json,
    Nifti,
    KiCadPcb,
    KiCadSchematic,
}

impl Format {
    fn mime(self, bytes: &[u8]) -> Result<&'static str, EngineError> {
        if !matches!(self, Self::Nifti) {
            std::str::from_utf8(bytes).map_err(|_| invalid_input())?;
        }
        Ok(match self {
            Self::Csv => "text/csv",
            Self::Plain => "text/plain",
            Self::Json => {
                serde_json::from_slice::<serde_json::Value>(bytes).map_err(|_| invalid_input())?;
                "application/json"
            }
            Self::Nifti => {
                if bytes.get(344..348) != Some(b"n+1\0") {
                    return Err(EngineError::new(
                        "invalid_nifti",
                        "Import an uncompressed single-file NIfTI-1 volume.",
                    ));
                }
                "application/x-nifti"
            }
            Self::KiCadPcb if bytes.trim_ascii_start().starts_with(b"(kicad_pcb") => {
                "application/x-kicad-pcb"
            }
            Self::KiCadSchematic if bytes.trim_ascii_start().starts_with(b"(kicad_sch") => {
                "application/x-kicad-schematic"
            }
            Self::KiCadPcb | Self::KiCadSchematic => {
                return Err(EngineError::new(
                    "invalid_kicad_document",
                    "Import a native single-file KiCad board or schematic.",
                ));
            }
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum AnalysisLanguage {
    Python,
    #[value(name = "quickjs")]
    QuickJs,
}

#[derive(Subcommand)]
pub(super) enum ToolCommand {
    /// Discover and compose approved read-only tools in offline QuickJS.
    CodeMode {
        #[command(subcommand)]
        command: code_mode::Command,
    },
    /// Register and invoke explicitly approved Streamable HTTP MCP tools.
    Mcp {
        #[command(subcommand)]
        command: http_mcp::Command,
    },
    /// List the bundled MCP identity and pinned read-only evidence contract.
    Catalog,
    /// Freeze a bounded local input as an immutable project edition.
    Import {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, value_enum)]
        format: Format,
    },
    /// Read one pinned UTF-8 result using the current read contract.
    Read {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        edition: String,
        #[arg(long)]
        contract: String,
        #[arg(long)]
        sha256: String,
    },
    /// Summarize one immutable CSV edition through the bundled stdio worker.
    Csv {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        edition: String,
        #[arg(long)]
        column: Option<String>,
        #[arg(long, default_value = "statistics.json")]
        output: String,
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
    },
    /// Execute one approved Python or JavaScript edition with pinned offline WASI inputs.
    Analyze {
        #[command(flatten)]
        scope: Scope,
        /// Root of the app-owned or staged Wasmtime runtime installation.
        #[arg(long)]
        runtime_dir: PathBuf,
        #[arg(long, value_enum)]
        language: AnalysisLanguage,
        #[arg(long)]
        script: String,
        #[arg(long)]
        input: Vec<String>,
        #[arg(long)]
        output: String,
        #[arg(long, value_enum)]
        format: Format,
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
    },
}

fn invalid_input() -> EngineError {
    EngineError::new(
        "invalid_tool_input",
        "Expected a bounded regular input file or exact name@version edition.",
    )
}

fn local_bytes(path: &Path) -> Result<Vec<u8>, EngineError> {
    if !symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(invalid_input());
    }
    let file = File::open(path).map_err(|_| invalid_input())?;
    let mut bytes = Vec::new();
    file.take(MAX_IMPORT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid_input())?;
    if bytes.is_empty() || bytes.len() > MAX_IMPORT {
        return Err(invalid_input());
    }
    Ok(bytes)
}

fn edition(
    store: &DesktopStore,
    project: &str,
    input: &str,
) -> Result<(Receipt, Vec<u8>), EngineError> {
    let (name, version) = input.rsplit_once('@').ok_or_else(invalid_input)?;
    let version = version
        .parse::<u64>()
        .ok()
        .filter(|version| *version > 0)
        .ok_or_else(invalid_input)?;
    store.publication(project, name, version)
}

fn signal_cancellation() -> (CancellationToken, tokio::task::JoinHandle<()>) {
    let cancel = CancellationToken::new();
    let signal_cancel = cancel.clone();
    let signal = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal_cancel.cancel();
        }
    });
    (cancel, signal)
}

pub(super) async fn execute(command: ToolCommand) -> Result<(), EngineError> {
    match command {
        ToolCommand::CodeMode { command } => code_mode::execute(command).await,
        ToolCommand::Mcp { command } => http_mcp::execute(command).await,
        ToolCommand::Catalog => {
            write_json(&json!({"mcp":[csv_catalog()],"read":[read_contract()]}))
        }
        ToolCommand::Import {
            scope,
            file,
            name,
            format,
        } => {
            let store = scope.open()?;
            store.require_project(&scope.project)?;
            let bytes = local_bytes(&file)?;
            let mime = format.mime(&bytes)?;
            write_json(&store.publish(&scope.project, &name, mime, None, &bytes)?)
        }
        ToolCommand::Read {
            scope,
            edition: reference,
            contract,
            sha256,
        } => {
            if read_contract()["hash"] != contract {
                return Err(EngineError::new(
                    "stale_contract",
                    "Select the current pinned artifact read contract.",
                ));
            }
            let (receipt, bytes) = edition(&scope.open()?, &scope.project, &reference)?;
            if receipt.sha256 != sha256 {
                return Err(EngineError::new(
                    "tool_integrity",
                    "The read exceeds its limit or differs from the pinned digest.",
                ));
            }
            let text = pinned_text(bytes, &sha256)?;
            write_json(&json!({"receipt":receipt,"text":text}))
        }
        ToolCommand::Csv {
            scope,
            edition: reference,
            column,
            output,
            timeout_ms,
        } => {
            if !(1..=30_000).contains(&timeout_ms) {
                return Err(EngineError::new(
                    "invalid_limits",
                    "Choose a timeout from 1 to 30,000 milliseconds.",
                ));
            }
            let store = scope.open()?;
            let (input_receipt, bytes) = edition(&store, &scope.project, &reference)?;
            if input_receipt.media_type != "text/csv" {
                return Err(invalid_input());
            }
            let executable = std::env::current_exe().map_err(|_| {
                EngineError::new("mcp_worker", "The native worker executable is unavailable.")
            })?;
            let (cancel, signal) = signal_cancellation();
            let result = calculate_csv(
                &executable,
                &bytes,
                column.as_deref(),
                Duration::from_millis(timeout_ms),
                cancel.clone(),
            )
            .await;
            tokio::task::yield_now().await;
            signal.abort();
            let result = result?;
            if cancel.is_cancelled() {
                return Err(EngineError::new("cancelled", "Tool was cancelled."));
            }
            let publication = store.publish(
                &scope.project,
                &output,
                "application/json",
                None,
                &result.bytes,
            )?;
            write_json(
                &json!({"input":input_receipt,"output":publication,"worker":{"sha256":result.sha256,"rowCount":result.row_count}}),
            )
        }
        ToolCommand::Analyze {
            scope,
            runtime_dir,
            language,
            script,
            input,
            output,
            format,
            timeout_ms,
        } => {
            if input.len() > 8 {
                return Err(invalid_input());
            }
            let store = scope.open()?;
            let (script_receipt, script_bytes) = edition(&store, &scope.project, &script)?;
            if script_receipt.media_type != "text/plain" || script_bytes.len() > MAX_IMPORT {
                return Err(invalid_input());
            }
            let mut snapshots = Vec::new();
            let mut snapshot_bytes = script_bytes.len();
            for reference in &input {
                let snapshot = edition(&store, &scope.project, reference)?;
                snapshot_bytes += snapshot.1.len();
                if snapshot.1.len() > MAX_IMPORT || snapshot_bytes > 2 * MAX_IMPORT {
                    return Err(invalid_input());
                }
                snapshots.push(snapshot);
            }
            let inputs: Vec<_> = snapshots
                .iter()
                .map(|(receipt, bytes)| Edition {
                    name: &receipt.name,
                    bytes,
                })
                .collect();
            let language = match language {
                AnalysisLanguage::Python => Language::Python,
                AnalysisLanguage::QuickJs => Language::QuickJs,
            };
            let (cancel, signal) = signal_cancellation();
            let result = run_analysis(
                AnalysisJob {
                    runtime: &runtime_dir,
                    language,
                    script: Edition {
                        name: &script_receipt.name,
                        bytes: &script_bytes,
                    },
                    inputs: &inputs,
                    output: &output,
                    timeout_ms,
                },
                cancel.clone(),
            )
            .await;
            tokio::task::yield_now().await;
            signal.abort();
            let result = result?;
            if cancel.is_cancelled() {
                return Err(EngineError::new("cancelled", "Tool was cancelled."));
            }
            let mime = format.mime(&result.bytes)?;
            let publication = store.publish(&scope.project, &output, mime, None, &result.bytes)?;
            let receipts: Vec<_> = snapshots.into_iter().map(|(receipt, _)| receipt).collect();
            write_json(
                &json!({"script":script_receipt,"inputs":receipts,"output":publication,
                "worker":{"identity":result.helper,"sha256":result.sha256}}),
            )
        }
    }
}
