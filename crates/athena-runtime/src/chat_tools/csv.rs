//! Analyze one attachment edition after the operator approves the model's request.
use super::{approval::ApprovalBroker, Artifact, Call, Output, Scope, Tool};
use athena_core::{EngineError, ToolDefinition};
use athena_storage::publication::Receipt;
use athena_tooling::csv;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub const NAME: &str = "analyze_attached_csv";

pub struct Csv {
    pub source: Receipt,
    pub approve: Arc<dyn ApprovalBroker>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    column: Option<String>,
}

impl Tool for Csv {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: format!("Compute the mean and missing-value count of the attached CSV {}. Use this for requests to analyze the selected CSV or calculate statistics. Specify a column by exact header if the user supplied it, otherwise summarize all columns. rowCount includes every data row. Each column count is numeric observations only. Missing and nonnumeric values are separate and excluded from the mean. The native host asks the operator to approve the analysis before reading the attachment.", self.source.name),
            parameters: json!({"type":"object","properties":{"column":{"type":"string","minLength":1,"maxLength":256}},"additionalProperties":false}),
        }
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            let args: Arguments = serde_json::from_value(arguments.clone()).map_err(|_| {
                EngineError::new(
                    "invalid_csv",
                    "Supply an exact column name or an empty arguments object.",
                )
            })?;
            csv::check_args(args.column.as_deref())?;
            scope.check_active()?;
            let source = &self.source;
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
            let receipt = scope.store.chat_attachment_receipt(
                scope.project,
                scope.session,
                &source.name,
                source.version,
                &source.sha256,
            )?;
            if &receipt != source
                || receipt.media_type != "text/csv"
                || !(1..=csv::MAX_INPUT).contains(&receipt.size)
            {
                return Err(EngineError::new(
                    "invalid_csv",
                    "Attach a UTF-8 CSV of at most 1 MiB.",
                ));
            }
            let column = args.column.as_ref().map_or_else(
                || "All columns".into(),
                |column| column.escape_default().to_string(),
            );
            scope.approve(self.approve.as_ref(), NAME, arguments, json!(source), format!(
                "Analyze the attached CSV in this conversation?\n\nFile: {} (edition {}, {} bytes)\nSHA-256: {}\nColumn: {}\n\nAthena will calculate the statistics locally and save a JSON result in this project.",
                source.name, source.version, source.size, source.sha256, column,
            )).await?;
            scope.check_approval_scope(self.approve.as_ref())?;
            let (verified, bytes) =
                scope
                    .store
                    .publication(scope.project, &source.name, source.version)?;
            if verified != receipt {
                return Err(EngineError::new(
                    "publication_digest_changed",
                    "The attachment edition no longer matches the approved receipt.",
                ));
            }
            let summary = csv::calculate(&bytes, args.column.as_deref())?;
            scope.check_active()?;
            let result = serde_json::to_value(summary).map_err(|_| {
                EngineError::new("invalid_csv", "Could not encode the CSV summary.")
            })?;
            let artifact = json!({"format":"athena-csv-analysis","tool":NAME,"projectId":scope.project,
                "sessionId":scope.session,"runId":scope.run,"source":source,"selection":arguments,
                "operatorApproval":true,"result":result});
            let report = serde_json::to_vec_pretty(&artifact)
                .map_err(|_| EngineError::new("invalid_csv", "Could not encode the CSV report."))?;
            let name = format!("{}-analysis.json", source.name.trim_end_matches(".csv"));
            Ok(Output {
                result,
                artifacts: vec![Artifact {
                    name,
                    media_type: "application/json",
                    bytes: report,
                }],
            })
        })
    }
}
