//! Offline, operator-reviewed analysis of one immutable project CSV.
use super::{host, research_api::workflow, Result};
use athena_core::EngineError;
use athena_research::emg::Pin;
use athena_storage::publication::{Publication, Receipt};
use athena_tooling::{
    code_mode::{self, CodeJob, CSV, READ},
    run_analysis, AnalysisJob, Edition, Language,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Python,
    CodeMode,
}

async fn execute(
    mode: Mode,
    runtime: &Path,
    source: &str,
    receipt: Receipt,
    bytes: Vec<u8>,
    cancel: athena_runtime::CancellationToken,
) -> Result<(Value, Value)> {
    match mode {
        Mode::Python => {
            let result = run_analysis(
                AnalysisJob {
                    runtime,
                    language: Language::Python,
                    script: Edition {
                        name: "analysis.py",
                        bytes: source.as_bytes(),
                    },
                    inputs: &[Edition {
                        name: "input.csv",
                        bytes: &bytes,
                    }],
                    output: "result.json",
                    timeout_ms: 10_000,
                },
                cancel,
            )
            .await?;
            let value = serde_json::from_slice(&result.bytes).map_err(|_| {
                EngineError::new(
                    "invalid_analysis_result",
                    "Write one JSON value to /outputs/result.json.",
                )
            })?;
            Ok((
                value,
                json!({"helper":result.helper,"outputSha256":result.sha256}),
            ))
        }
        Mode::CodeMode => {
            let hashes = code_mode::catalog()
                .iter()
                .filter_map(|entry| entry["hash"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            let tools = code_mode::grants(&hashes)?;
            let key = format!("{}@{}", receipt.name, receipt.version);
            let input = json!({"edition":key,"sha256":receipt.sha256});
            let editions = BTreeMap::from([(key, (receipt, bytes))]);
            let inputs = [input];
            let mut result = code_mode::execute(
                CodeJob {
                    runtime,
                    source: source.as_bytes(),
                    tools: &tools,
                    inputs: &inputs,
                    timeout_ms: 10_000,
                },
                cancel,
                |tool, args| match tool.id.as_str() {
                    READ => code_mode::read_granted(args, &editions),
                    CSV => code_mode::summarize_csv(args),
                    _ => Err(EngineError::new(
                        "code_mode_tool_denied",
                        "The selected tool is outside this grant.",
                    )),
                },
            )
            .await?;
            let value = result.value.take();
            Ok((value, json!({"execution":result,"tools":tools})))
        }
    }
}

#[tauri::command]
pub(crate) async fn native_analysis_run(
    app: AppHandle,
    project_id: String,
    session_id: String,
    input: Pin,
    mode: Mode,
    source: String,
) -> Result<Value> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    if source.trim().is_empty() || source.len() > code_mode::SOURCE_BYTES {
        return Err(EngineError::new(
            "invalid_analysis_source",
            "Provide a script of at most 16 KiB.",
        ));
    }
    let (receipt, bytes) = input.open(&owner.store, &project_id)?;
    if receipt.media_type != "text/csv" || bytes.len() > code_mode::RESULT_BYTES {
        return Err(EngineError::new(
            "invalid_analysis_input",
            "Select a CSV edition of at most 128 KiB.",
        ));
    }
    let runtime = app
        .path()
        .resource_dir()
        .map_err(|_| {
            EngineError::new(
                "analysis_unavailable",
                "The bundled analysis runtime is unavailable.",
            )
        })?
        .join("host/analysis-runtime");
    let source_sha = format!("{:x}", Sha256::digest(source.as_bytes()));
    let grant = match mode {
        Mode::Python => "Offline Python, read input.csv, write result.json",
        Mode::CodeMode => "Offline QuickJS, read the selected edition and compute CSV statistics",
    };
    let approval = format!(
        "{grant}\nTime limit: 10 s\nCSV: {}@{}\nInput SHA-256: {}\nScript SHA-256: {source_sha}",
        receipt.name, receipt.version, receipt.sha256
    );
    workflow::confirm(&app, approval).await?;
    let task = workflow::start(
        &app,
        &owner,
        &project_id,
        &session_id,
        "Run reviewed offline analysis",
    )?;
    let result = async {
        let (value, trace) = execute(
            mode,
            &runtime,
            &source,
            receipt.clone(),
            bytes,
            task.cancel.clone(),
        )
        .await?;
        if task.cancel.is_cancelled() {
            return Err(EngineError::new("cancelled", "Analysis cancelled."));
        }
        workflow::require_selection(&owner.store, &project_id, &session_id)?;
        let output = serde_json::to_vec(&value)
            .map_err(|_| EngineError::new("invalid_analysis_result", "Invalid JSON output."))?;
        let audit = json!({
            "input": receipt, "scriptSha256": source_sha, "approvedOperation": grant, "trace": trace
        })
        .to_string();
        let run = &task.run;
        let files = owner.store.publish_bundle(
            &project_id,
            None,
            &[
                Publication {
                    name: &format!("analysis-{run}-source.txt"),
                    media_type: "text/plain",
                    bytes: source.as_bytes(),
                },
                Publication {
                    name: &format!("analysis-{run}-result.json"),
                    media_type: "application/json",
                    bytes: &output,
                },
                Publication {
                    name: &format!("analysis-{run}-receipt.json"),
                    media_type: "application/json",
                    bytes: audit.as_bytes(),
                },
            ],
        )?;
        Ok(json!({ "files": files }))
    }
    .await;
    workflow::finish(&app, &project_id, &task, "Offline analysis", result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires the staged Wasmtime helper and both pinned guests"]
    async fn real_desktop_analysis_entry_uses_the_same_approved_input() {
        let runtime = std::path::PathBuf::from(
            std::env::var_os("ATHENA_TEST_ANALYSIS_RUNTIME").expect("Staged analysis runtime"),
        );
        let bytes = b"amplitude\n2\n4\n";
        let receipt = Receipt {
            project: "study".into(),
            name: "emg.csv".into(),
            version: 1,
            media_type: "text/csv".into(),
            session: None,
            run: None,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            size: bytes.len(),
        };
        let python = r#"import json, csv
from pathlib import Path
with open("input.csv") as f:
    values = [float(row["amplitude"]) for row in csv.DictReader(f)]
Path("/outputs/result.json").write_text(json.dumps(sum(values)/len(values)))
"#;
        let js = r#"const input = await call({...tools["athena.artifacts.read_file"],args:inputs[0]});
const summary = await call({...tools["athena.analysis.csv_statistics"],args:{csv:input.text,column:"amplitude"}});
return summary.statistics[0].mean;"#;
        for (mode, script) in [(Mode::Python, python), (Mode::CodeMode, js)] {
            let (value, trace) = execute(
                mode,
                &runtime,
                script,
                receipt.clone(),
                bytes.to_vec(),
                athena_runtime::CancellationToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(value.as_f64(), Some(3.0));
            assert!(trace.is_object());
        }
    }
}
