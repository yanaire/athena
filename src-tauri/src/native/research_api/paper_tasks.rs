//! Connect admitted model stages to the selected conversation without exposing private model traffic.
use super::{emg_tasks::Parent, Pin, Result};
use athena_core::EngineError;
use athena_research::writing::progress::{StageTask, StageUpdate};
use serde_json::json;

pub(super) fn record(
    parent: &Parent<'_>,
    source: &Pin,
    lead_id: &str,
    task: &StageTask,
    update: StageUpdate<'_>,
) -> Result<()> {
    let mut payload = json!({
        "operation":task.operation, "botId":task.bot, "botRevision":task.revision,
        "sessionId":task.session, "runId":task.run, "taskId":task.task, "delegated":task.bot != lead_id
    });
    let event = match update {
        StageUpdate::Started { input_editions } => {
            payload["inputEditions"] = json!(input_editions);
            // The outline is the first stage. Its run.started proves that role and input checks passed.
            if task.operation == "paper_outline" {
                parent.record(
                    "workflow.started",
                    &json!({"stage":"paper_writing","source":source}),
                )?;
            }
            "workflow.task_started"
        }
        StageUpdate::Completed {
            editions,
            editorial_status,
        } => {
            if editions.is_empty() {
                return Err(EngineError::new(
                    "missing_stage_edition",
                    "A completed manuscript stage requires a published edition.",
                ));
            }
            for edition in editions {
                if edition.project != parent.project
                    || edition.session.as_deref() != Some(&task.session)
                    || edition.run.as_deref() != Some(&task.run)
                    || Pin::from(edition).open(parent.store, parent.project)?.0 != *edition
                {
                    return Err(EngineError::new(
                        "edition_changed",
                        "A manuscript stage output differed from its stored edition.",
                    ));
                }
            }
            payload["editions"] = json!(editions);
            if let Some(status) = editorial_status {
                payload["editorialStatus"] = json!(status);
            }
            "workflow.task_completed"
        }
        StageUpdate::Failed(code) => {
            payload["code"] = json!(code);
            if code == "cancelled" {
                "workflow.task_cancelled"
            } else {
                "workflow.task_failed"
            }
        }
    };
    parent.record(event, &payload)
}

#[cfg(test)]
#[path = "paper_tasks/tests.rs"]
mod tests;
