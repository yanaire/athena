//! Direct execution of the tool registry supplied by an authenticated host.
use super::{Access, Scope};
use crate::{
    cancelled, charge, check_active, denied, timeout, ActiveRun, Actor, CancellationToken,
};
use athena_core::{EngineError, Event, ToolDefinition};
use athena_storage::publication::{Publication, Receipt};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use tokio::time::Instant;

pub struct Invocation<'a> {
    pub session: &'a str,
    pub run: &'a str,
    pub name: &'a str,
    pub arguments: &'a Value,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionReceipt {
    pub project: String,
    pub session: String,
    pub run: String,
    pub tool: String,
    pub arguments_sha256: String,
    pub result: Value,
    pub editions: Vec<Receipt>,
    pub journal_sequence: u64,
}

fn ambiguous_tool() -> EngineError {
    EngineError::new(
        "invalid_tool_registry",
        "Registered tool names must be unique.",
    )
}

/// Read only the definitions in the host's scoped registry. Discovery grants no approval.
pub fn discover(access: Access<'_>, session: &str) -> Result<Vec<ToolDefinition>, EngineError> {
    access
        .store
        .require_session_lead(access.project, session, None)?;
    let definitions: Vec<_> = access.tools.iter().map(|tool| tool.definition()).collect();
    let mut names = HashSet::new();
    if !definitions.iter().all(|tool| names.insert(&tool.name)) {
        return Err(ambiguous_tool());
    }
    Ok(definitions)
}

/// Execute one tool without a model or conversation messages. The host supplies
/// the approved scope and registration. Tools keep their own validation and approval.
/// A run ID is single-use. Recover completed results through the session journal.
pub async fn execute(
    access: Access<'_>,
    invocation: Invocation<'_>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<ExecutionReceipt, EngineError> {
    execute_scoped(access, invocation, cancel, deadline, false, |_| {}).await
}

/// Execute one registered tool using this writer's active chief run lease.
/// The caller owns the run lifecycle.
pub async fn execute_in_run(
    access: Access<'_>,
    invocation: Invocation<'_>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<ExecutionReceipt, EngineError> {
    execute_in_run_observed(access, invocation, cancel, deadline, |_| {}).await
}

/// Report each tool event after its journal transaction commits.
pub async fn execute_in_run_observed(
    access: Access<'_>,
    invocation: Invocation<'_>,
    cancel: &CancellationToken,
    deadline: Instant,
    observed: impl Fn(&Event),
) -> Result<ExecutionReceipt, EngineError> {
    execute_scoped(access, invocation, cancel, deadline, true, observed).await
}

async fn execute_scoped(
    access: Access<'_>,
    invocation: Invocation<'_>,
    cancel: &CancellationToken,
    deadline: Instant,
    in_run: bool,
    observed: impl Fn(&Event),
) -> Result<ExecutionReceipt, EngineError> {
    let Invocation {
        session,
        run,
        name,
        arguments,
    } = invocation;
    let Access {
        store,
        project,
        tools,
    } = access;
    store.require_session_lead(project, session, None)?;
    check_active(cancel, deadline)?;
    let mut matching = tools.iter().filter(|tool| tool.definition().name == name);
    let tool = matching.next().ok_or_else(denied)?;
    if matching.next().is_some() {
        return Err(ambiguous_tool());
    }
    let invalid = || EngineError::new("invalid_call", "Expected a tool arguments object.");
    if !arguments.is_object() {
        return Err(invalid());
    }
    let arguments_json = serde_json::to_vec(arguments).map_err(|_| invalid())?;
    let limit = crate::Limits::default().max_output_bytes;
    let mut bytes = 0;
    charge(&mut bytes, arguments_json.len(), limit)?;
    let digest = athena_tooling::plugins::sha256(&arguments_json);
    let journal = store.journal();
    check_active(cancel, deadline)?;
    let mut payload = json!({"source":"direct","name":name,"argumentsSha256":digest});
    let mut lease = if in_run {
        payload["source"] = json!("study");
        payload["round"] = json!(1);
        payload["id"] = json!(uuid::Uuid::new_v4().to_string());
        let event = journal.record_run_tool_started(project, (session, run), &payload)?;
        observed(&event);
        None
    } else {
        journal.begin_tool_run(session, run, name)?;
        Some(ActiveRun {
            store: journal,
            session,
            id: run,
            active: true,
            actor: Actor::Chief(Some(project)),
            skill_selection: Vec::new(),
            engineering: None,
            chat: None,
        })
    };
    let outcome = async {
        if lease.is_some() {
            journal.record_event(session, run, "tool.started", &payload)?;
        }
        check_active(cancel, deadline)?;
        let scope = Scope {
            store,
            project,
            session,
            run,
            cancel,
            deadline,
        };
        let output = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(cancelled()),
            _ = tokio::time::sleep_until(deadline) => Err(timeout()),
            result = async { tool.call(arguments, scope).await } => result,
        }?;
        check_active(cancel, deadline)?;
        let result_size = serde_json::to_vec(&output.result)
            .map_err(|_| {
                EngineError::new("invalid_tool_result", "Could not encode the tool result.")
            })?
            .len();
        charge(&mut bytes, result_size, limit)?;
        let editions: Vec<_> = output
            .artifacts
            .iter()
            .map(|artifact| Publication {
                name: &artifact.name,
                media_type: artifact.media_type,
                bytes: &artifact.bytes,
            })
            .collect();
        let mut completed = payload.clone();
        completed["result"] = output.result;
        let check = || check_active(cancel, deadline);
        if in_run {
            journal.publish_run_tool_completed(
                project,
                (session, run),
                &completed,
                &editions,
                check,
            )
        } else {
            journal.complete_with_publications(
                project,
                session,
                run,
                &[],
                &completed,
                &editions,
                check,
            )
        }
    }
    .await;
    let mut event = match outcome {
        Ok(event) => {
            if in_run {
                observed(&event);
            }
            event
        }
        Err(error) => {
            if !in_run {
                payload = json!({"source":"direct","name":name});
            }
            payload["code"] = json!(error.code);
            let event = journal.record_event(session, run, "tool.failed", &payload)?;
            observed(&event);
            if let Some(lease) = &mut lease {
                let kind = if error.code == "cancelled" {
                    "run.cancelled"
                } else {
                    "run.failed"
                };
                journal.finish(session, run, kind, &json!({"code":error.code}))?;
                lease.active = false;
            }
            return Err(error);
        }
    };
    if let Some(lease) = &mut lease {
        lease.active = false;
    }
    let editions = serde_json::from_value(event.payload["workflowReceipt"]["editions"].take())
        .map_err(|_| EngineError::new("storage_error", "Invalid publication receipt."))?;
    Ok(ExecutionReceipt {
        project: project.into(),
        session: session.into(),
        run: run.into(),
        tool: name.into(),
        arguments_sha256: digest,
        result: event.payload["result"].take(),
        editions,
        journal_sequence: event.seq,
    })
}
