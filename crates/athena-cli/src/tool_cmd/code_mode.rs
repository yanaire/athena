use super::{edition, signal_cancellation, write_json, Scope};
use athena_core::EngineError;
use athena_storage::{publication::Receipt, DesktopStore};
use athena_tooling::{
    code_mode::{self, CodeJob, CSV, READ},
    pinned_text,
};
use clap::Subcommand;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Discover the native read-only tool contracts.
    Catalog {
        #[arg(long, conflicts_with = "query")]
        id: Option<String>,
        #[arg(long)]
        query: Option<String>,
    },
    /// Execute one pinned project QuickJS body with explicitly granted host callbacks.
    Run {
        #[command(flatten)]
        scope: Scope,
        /// App-owned or trusted staged Wasmtime/QuickJS installation.
        #[arg(long)]
        runtime_dir: PathBuf,
        /// Immutable text edition containing an asynchronous JavaScript function body.
        #[arg(long)]
        script: String,
        /// Exact current SHA-256 of a tool contract from code-mode catalog.
        #[arg(long, required = true)]
        tool: Vec<String>,
        /// Immutable text or CSV edition available to this guest through the read tool.
        #[arg(long)]
        grant_edition: Vec<String>,
        #[arg(long)]
        output: String,
        #[arg(long, default_value_t = 3000, value_parser = clap::value_parser!(u64).range(1..=10_000))]
        timeout_ms: u64,
        #[arg(long)]
        approve: bool,
    },
}

fn denied() -> EngineError {
    EngineError::new(
        "code_mode_edition_denied",
        "The call requires an explicitly granted exact edition and digest in this project.",
    )
}

fn output_name(value: &str) -> bool {
    value.len() <= 180
        && value.ends_with(".json")
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

pub(super) async fn execute(command: Command) -> Result<(), EngineError> {
    match command {
        Command::Catalog { id, query } => {
            let available = code_mode::catalog();
            if let Some(id) = id {
                let found = available
                    .iter()
                    .find(|tool| tool["id"] == id)
                    .ok_or_else(|| {
                        EngineError::new(
                            "code_mode_tool_denied",
                            "This tool is unavailable in native Code Mode.",
                        )
                    })?;
                return write_json(found);
            }
            if query.as_ref().is_some_and(|query| query.len() > 120) {
                return Err(EngineError::new(
                    "invalid_code_mode",
                    "Code Mode search text exceeds its byte limit.",
                ));
            }
            let query = query.as_deref().unwrap_or("").trim().to_lowercase();
            let found: Vec<_> = available
                .into_iter()
                .filter(|tool| {
                    tool["id"]
                        .as_str()
                        .is_some_and(|id| id.to_lowercase().contains(&query))
                        || tool["description"]
                            .as_str()
                            .is_some_and(|text| text.to_lowercase().contains(&query))
                })
                .collect();
            write_json(&json!({"tools":found}))
        }
        Command::Run {
            scope,
            runtime_dir,
            script,
            tool,
            grant_edition,
            output,
            timeout_ms,
            approve,
        } => {
            if !approve {
                return Err(EngineError::new(
                    "code_mode_approval_required",
                    "Explicitly approve this Code Mode run.",
                ));
            }
            let tools = code_mode::grants(&tool)?;
            if grant_edition.len() > 4 || !output_name(&output) {
                return Err(EngineError::new(
                    "invalid_code_mode",
                    "Choose up to four editions and one JSON publication name.",
                ));
            }
            if !grant_edition.is_empty() && !tools.contains_key(READ) {
                return Err(denied());
            }
            let store = DesktopStore::open_existing(&scope.db)?;
            let (source, source_bytes) = edition(&store, &scope.project, &script)?;
            if source.media_type != "text/plain" || source_bytes.len() > code_mode::SOURCE_BYTES {
                return Err(EngineError::new(
                    "invalid_code_mode",
                    "Expected a bounded plain-text script edition.",
                ));
            }
            let mut grants: BTreeMap<String, (Receipt, Vec<u8>)> = BTreeMap::new();
            for reference in grant_edition {
                let (receipt, bytes) = edition(&store, &scope.project, &reference)?;
                if !matches!(
                    receipt.media_type.as_str(),
                    "text/plain" | "text/csv" | "application/json"
                ) || bytes.len() > code_mode::RESULT_BYTES
                {
                    return Err(denied());
                }
                let exact = format!("{}@{}", receipt.name, receipt.version);
                if grants.insert(exact, (receipt, bytes)).is_some() {
                    return Err(denied());
                }
            }
            let inputs: Vec<_> = grants.iter().map(|(reference, (receipt, _))| {
                json!({"edition": reference, "sha256": receipt.sha256})
            }).collect();
            let (cancel, signal) = signal_cancellation();
            let result = code_mode::execute(
                CodeJob {
                    runtime: &runtime_dir,
                    source: &source_bytes,
                    tools: &tools,
                    inputs: &inputs,
                    timeout_ms,
                },
                cancel.clone(),
                |pin, arguments| match pin.id.as_str() {
                    READ => {
                        let map = arguments
                            .as_object()
                            .filter(|args| args.len() == 2)
                            .ok_or_else(denied)?;
                        let edition = map
                            .get("edition")
                            .and_then(Value::as_str)
                            .ok_or_else(denied)?;
                        let sha256 = map
                            .get("sha256")
                            .and_then(Value::as_str)
                            .ok_or_else(denied)?;
                        let (receipt, bytes) = grants
                            .get(edition)
                            .filter(|(receipt, _)| receipt.sha256 == sha256)
                            .ok_or_else(denied)?;
                        let text = pinned_text(bytes.clone(), sha256)?;
                        Ok(json!({"receipt":receipt,"text":text}))
                    }
                    CSV => code_mode::summarize_csv(arguments),
                    _ => Err(denied()),
                },
            )
            .await;
            signal.abort();
            let result = result?;
            if cancel.is_cancelled() {
                return Err(EngineError::new("cancelled", "Code Mode was cancelled."));
            }
            if result.source_sha256 != source.sha256 {
                return Err(denied());
            }
            let records: Vec<_> = grants.values().map(|(receipt, _)| receipt).collect();
            let record = json!({
                "format":"athena-native-code-mode","version":1,"operatorApproval":true,
                "script":source,"tools":tools,"inputEditions":records,"execution":result,
            });
            let bytes = serde_json::to_vec(&record).map_err(|_| {
                EngineError::new(
                    "invalid_code_mode",
                    "Could not encode the verified Code Mode receipt.",
                )
            })?;
            let receipt =
                store.publish(&scope.project, &output, "application/json", None, &bytes)?;
            write_json(&json!({"receipt":receipt,"result":record}))
        }
    }
}
