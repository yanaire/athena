use super::{error, experiment, signal, to_value, Experiment, Protocol, Result, Study};
use athena_core::{v040::SelectionContext, ToolDefinition};
use athena_runtime::chat_tools::{approval::ApprovalBroker, Artifact, Call, Output, Scope, Tool};
use athena_storage::ScientificBlobStore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub(super) enum Operation {
    Classify(Protocol),
    VerifyClassification(Box<(Protocol, Experiment, Experiment)>),
    Measure(ScientificBlobStore, SelectionContext),
    VerifySignal(
        ScientificBlobStore,
        SelectionContext,
        Box<signal::SignalResult>,
    ),
}

impl Operation {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Classify(_) => "study_python_classification",
            Self::VerifyClassification(_) => "study_python_verification",
            Self::Measure(..) => "study_signal_rms",
            Self::VerifySignal(..) => "study_signal_verification",
        }
    }

    fn description(&self) -> &'static str {
        match self {
            Self::Classify(_) => "Run the frozen classification protocol on synthetic data in local Python.",
            Self::VerifyClassification(_) => "Replay the synthetic classification in a fresh local Python process and independently recount the predictions.",
            Self::Measure(..) => "Measure RMS in a selected interval of an exact recording edition.",
            Self::VerifySignal(..) => "Reopen the exact recording edition and compare selected-window RMS against the saved result.",
        }
    }

    fn approval_summary(&self) -> String {
        match self {
            Self::Classify(protocol) => format!(
                "{}\n\n• Dataset: {:?} (synthetic)\n• Design: {} groups × {} samples/group (seed {})\n• Preregistered threshold: {:+.3} balanced accuracy\n• Hypothesis: {}",
                self.description(),
                protocol.dataset,
                protocol.groups,
                protocol.samples_per_group,
                protocol.seed,
                protocol.minimum_improvement,
                protocol.hypothesis.trim(),
            ),
            Self::VerifyClassification(inputs) => format!(
                "{}\n\n• Dataset: {:?} (fresh-kernel replay)\n• Design: {} groups × {} samples/group (seed {})\n• Preregistered threshold: {:+.3} balanced accuracy",
                self.description(),
                inputs.0.dataset,
                inputs.0.groups,
                inputs.0.samples_per_group,
                inputs.0.seed,
                inputs.0.minimum_improvement,
            ),
            Self::Measure(_, selection) | Self::VerifySignal(_, selection, _) => format!(
                "{}\n\n• Recording: {} (edition v{})",
                self.description(),
                selection.artifact_id,
                selection.artifact_version,
            ),
        }
    }

    fn subject(&self) -> Result<Value> {
        match self {
            Self::Classify(protocol) => to_value(protocol),
            Self::VerifyClassification(inputs) => Ok(json!({
                "protocol": inputs.0,
                "baseline_sha256": digest(&inputs.1)?,
                "proposed_sha256": digest(&inputs.2)?,
            })),
            Self::Measure(_, selection) => to_value(selection),
            Self::VerifySignal(_, selection, baseline) => Ok(json!({
                "selection": selection,
                "baseline_sha256": digest(baseline.as_ref())?,
            })),
        }
    }

    async fn run(&self, scope: Scope<'_>) -> Result<Value> {
        let time = scope
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        match self {
            Self::Classify(protocol) => {
                let [baseline, proposed] =
                    experiment::execute_pair(protocol, scope.cancel, time).await?;
                Ok(json!({ "baseline": baseline, "proposed": proposed }))
            }
            Self::VerifyClassification(inputs) => {
                let (protocol, baseline, proposed) = inputs.as_ref();
                to_value(
                    &experiment::verify(protocol, baseline, proposed, scope.cancel, time).await?,
                )
            }
            Self::Measure(blobs, selection) | Self::VerifySignal(blobs, selection, _) => {
                let plan = signal::resolve(blobs, scope.project, selection)?;
                let blobs = blobs.clone();
                let cancel = scope.cancel.clone();
                let deadline = scope.deadline.into_std();
                let result =
                    tokio::task::spawn_blocking(move || plan.compute(&blobs, &cancel, deadline))
                        .await
                        .map_err(|_| {
                            error("signal_read_failed", "The signal worker did not complete.")
                        })??;
                match self {
                    Self::VerifySignal(_, _, baseline) => Ok(json!({
                        "reproduced": baseline.matches_replay(&result),
                        "method": "exact_edition_replay",
                        "signal": result,
                    })),
                    _ => to_value(&result),
                }
            }
        }
    }
}

fn digest(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_vec(value)
        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
        .map_err(|_| error("research_receipt", "Cannot encode a research input."))
}

pub(super) struct StudyTool {
    operation: Operation,
    subject: Value,
    arguments: Value,
    approval: std::sync::Arc<dyn ApprovalBroker>,
    artifact: String,
}

impl StudyTool {
    pub(super) fn new(
        study: &Study,
        operation: Operation,
        approval: std::sync::Arc<dyn ApprovalBroker>,
    ) -> Result<Self> {
        let subject = operation.subject()?;
        let arguments = json!({ "inputSha256": digest(&subject)? });
        let artifact = format!(
            "{}-{}-{}.json",
            super::docs_prefix(study),
            study.attempt(),
            operation.name()
        );
        Ok(Self {
            operation,
            subject,
            arguments,
            approval,
            artifact,
        })
    }

    pub(super) fn arguments(&self) -> Value {
        self.arguments.clone()
    }
}

impl Tool for StudyTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.operation.name().into(),
            description: self.operation.description().into(),
            parameters: json!({
                "type": "object",
                "required": ["inputSha256"],
                "additionalProperties": false,
                "properties": { "inputSha256": { "const": self.arguments["inputSha256"] } }
            }),
        }
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            if arguments != &self.arguments {
                return Err(error(
                    "invalid_call",
                    "Tool arguments must match the frozen study input.",
                ));
            }
            scope.check_approval_scope(&*self.approval)?;
            scope
                .approve(
                    &*self.approval,
                    self.operation.name(),
                    arguments,
                    self.subject.clone(),
                    self.operation.approval_summary(),
                )
                .await?;
            scope.check_approval_scope(&*self.approval)?;
            let result = self.operation.run(scope).await?;
            let bytes = serde_json::to_vec_pretty(&result)
                .map_err(|_| error("research_receipt", "Cannot encode the study tool result."))?;
            Ok(Output {
                result,
                artifacts: vec![Artifact {
                    name: self.artifact.clone(),
                    media_type: "application/json",
                    bytes,
                }],
            })
        })
    }
}
