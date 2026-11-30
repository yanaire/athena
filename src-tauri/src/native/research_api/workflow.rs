//! Operator-initiated workflows scoped to the selected native conversation.
use super::super::{emit_to_native, host, NativeHost, Reservation, Result, WINDOW};
use athena_core::EngineError;
use athena_research::{
    discovery,
    emg::{self, Hypothesis, Pin},
    mission, writing,
};
use athena_storage::{publication::Receipt, DesktopStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

pub(in crate::native) fn require_selection(
    store: &DesktopStore,
    project: &str,
    session: &str,
) -> Result<()> {
    let selection = store.selection()?;
    if selection.selected_project_id.as_deref() != Some(project)
        || selection.selected_session_id.as_deref() != Some(session)
    {
        return Err(EngineError::new(
            "research_selection_changed",
            "Select the research project and conversation first.",
        ));
    }
    store.require_writable_session(project, session)
}

pub(in crate::native) async fn confirm(app: &AppHandle, message: String) -> Result<()> {
    let window = app
        .get_webview_window(WINDOW)
        .ok_or_else(|| EngineError::new("window_unavailable", "Native window unavailable."))?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(message)
        .title("Approve research action")
        .parent(&window)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Approve".into(),
            "Cancel".into(),
        ))
        .show(move |answer| {
            let _ = sender.send(answer);
        });
    if receiver.await.unwrap_or(false) {
        Ok(())
    } else {
        Err(EngineError::new(
            "approval_declined",
            "Research action was cancelled.",
        ))
    }
}

pub(in crate::native) fn start(
    app: &AppHandle,
    owner: &std::sync::Arc<NativeHost>,
    project: &str,
    session: &str,
    label: &str,
) -> Result<Reservation> {
    require_selection(&owner.store, project, session)?;
    let task = owner.reserve(session)?;
    let event = owner.store.journal().begin_run(session, &task.run, label)?;
    emit_to_native(app.clone())(project, &event);
    Ok(task)
}

pub(in crate::native) fn finish<T: Serialize>(
    app: &AppHandle,
    project: &str,
    task: &Reservation,
    label: &str,
    result: Result<T>,
) -> Result<T> {
    let journal = task.host.store.journal();
    let result = result.and_then(|output| {
        if task.cancel.is_cancelled() {
            return Err(EngineError::new(
                "cancelled",
                "The action was cancelled. Committed editions are available in Results.",
            ));
        }
        // Stage receipts may contain a full manuscript or detailed study.
        // The terminal event points to its immutable identity when available.
        let value = serde_json::to_value(&output)
            .map_err(|_| EngineError::new("research_result", "Invalid result."))?;
        let candidate = value
            .get("receipt")
            .or_else(|| value.pointer("/manifest/receipt"))
            .unwrap_or(&value);
        let mut pins = Vec::new();
        if value.get("metrics").is_some() {
            pins.extend(
                ["metrics", "figure", "verification", "summary", "windows"]
                    .into_iter()
                    .filter_map(|key| value.get(key)),
            );
            pins.extend(value.pointer("/literature/receipt"));
        } else if let Some(iterations) = value["iterations"].as_array() {
            pins.push(candidate);
            for iteration in iterations {
                pins.extend(iteration.pointer("/proposal/receipt"));
                pins.extend(iteration.pointer("/approval/receipt"));
                pins.extend(iteration.pointer("/checkpoint/receipt"));
                pins.extend(iteration.pointer("/checkpoint/data/assessed/input"));
            }
        } else if value.get("frozen_inputs").is_some() {
            pins.extend(
                [
                    "receipt",
                    "latest_draft",
                    "frozen_inputs",
                    "evidence",
                    "figure",
                ]
                .into_iter()
                .filter_map(|key| value.get(key)),
            );
        } else if let Some(files) = value["files"].as_array() {
            pins.extend(files);
        } else {
            pins.push(candidate);
        }
        let mut editions = Vec::new();
        for pin in pins {
            if let Ok(receipt) = serde_json::from_value::<Receipt>(pin.clone()) {
                let (current, _) = Pin::from(&receipt).open(&task.host.store, project)?;
                if current != receipt {
                    return Err(EngineError::new(
                        "edition_changed",
                        "A completed workflow receipt differed from its publication.",
                    ));
                }
                if !editions.contains(&current) {
                    editions.push(current);
                }
            }
        }
        let summary = if let Some(status) = value["status"].as_str() {
            format!("{label}: {status}.")
        } else if let Some(phase) = value["phase"].as_str() {
            format!("{label}: {phase}.")
        } else {
            label.to_owned()
        };
        let event = journal.complete(
            &task.session,
            &task.run,
            &[],
            &json!({"summary":summary,"workflowReceipt":{"editions":editions}}),
        )?;
        emit_to_native(app.clone())(project, &event);
        Ok(output)
    });
    match result {
        Ok(output) => Ok(output),
        Err(error) => {
            let state = if task.cancel.is_cancelled() {
                "run.cancelled"
            } else {
                "run.failed"
            };
            let event = journal.finish(
                &task.session,
                &task.run,
                state,
                &json!({"code":error.code,"summary":error.message}),
            )?;
            emit_to_native(app.clone())(project, &event);
            Err(error)
        }
    }
}

#[derive(Serialize)]
pub(crate) struct EmgResult {
    #[serde(flatten)]
    analysis: emg::Output,
    #[serde(skip_serializing_if = "Option::is_none")]
    literature: Option<Value>,
}

#[tauri::command]
pub(crate) async fn native_emg_analyze(
    app: AppHandle,
    project_id: String,
    session_id: String,
    source: Pin,
    synthetic: bool,
    literature_query: Option<String>,
) -> Result<EmgResult> {
    let owner = host(&app)?;
    require_selection(&owner.store, &project_id, &session_id)?;
    if source.open(&owner.store, &project_id)?.0.media_type != "text/csv" {
        return Err(EngineError::new(
            "invalid_emg",
            "Select a registered text/csv edition.",
        ));
    }
    if let Some(query) = &literature_query {
        if query.trim().is_empty() || query.len() > 250 || query.chars().any(char::is_control) {
            return Err(EngineError::new(
                "invalid_query",
                "Use a short public literature query.",
            ));
        }
        confirm(
            &app,
            format!("Send only this search phrase to Crossref?\n\n{query}"),
        )
        .await?;
    }
    let task = start(
        &app,
        &owner,
        &project_id,
        &session_id,
        "Analyze the selected condition-labelled EMG CSV",
    )?;
    let result = async {
        let reader = owner.clone();
        let project = project_id.clone();
        let compute = tauri::async_runtime::spawn_blocking(move || {
            emg::analyze(&reader.store, &project, &source, synthetic)
        });
        let search = async {
            let query = literature_query?;
            let creds = discovery::Credentials {
                contact: None,
                openalex_key: None,
                semantic_key: None,
            };
            let lookup = discovery::search_and_publish(
                &owner.store,
                &project_id,
                "crossref",
                &query,
                5,
                creds,
            );
            Some(tokio::select! {
                result=lookup=>match result{
                    Ok((receipt,records))=>json!({"receipt":receipt,"count":records.papers.len()}),
                    Err(error)=>json!({"error":error}),
                },
                ()=task.cancel.cancelled()=>json!({"error":{"code":"cancelled"}}),
            })
        };
        let (data, literature) = tokio::join!(compute, search);
        let analysis = data.map_err(|_| {
            EngineError::new("analysis_failed", "The EMG analysis worker stopped.")
        })??;
        Ok(EmgResult {
            analysis,
            literature,
        })
    }
    .await;
    finish(
        &app,
        &project_id,
        &task,
        "EMG condition metrics and numerical cross-check published",
        result,
    )
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum MissionAction {
    PlanEmg(Hypothesis),
    Propose {
        title: String,
        overall: String,
        planner: String,
        candidates: Vec<Pin>,
        max_iterations: usize,
        timeout_seconds: u64,
    },
    Approve {
        mission: String,
        proposal_sha256: String,
        note: String,
    },
    Run {
        mission: String,
    },
    Status {
        mission: String,
    },
    Next {
        mission: String,
    },
    Stop {
        mission: String,
        note: String,
    },
}

fn encode(data: &impl Serialize) -> Result<Value> {
    serde_json::to_value(data)
        .map_err(|_| EngineError::new("research_result", "Could not encode research result."))
}

fn plan_version(store: &DesktopStore, project: &str, pin: &Pin) -> Result<u64> {
    if pin.name != "experiment-plan.json" {
        return Err(EngineError::new(
            "invalid_plan",
            "Select an experiment-plan edition.",
        ));
    }
    pin.open(store, project)?;
    Ok(pin.version)
}

#[tauri::command]
pub(crate) async fn native_numeric_mission(
    app: AppHandle,
    project_id: String,
    session_id: String,
    action: MissionAction,
) -> Result<Value> {
    let owner = host(&app)?;
    let project = project_id.as_str();
    require_selection(&owner.store, project, &session_id)?;
    match &action {
        MissionAction::Status { mission: id } => {
            return encode(&mission::status(&owner.store, project, id)?)
        }
        MissionAction::Stop { mission: id, note } => {
            return encode(&mission::stop(&owner.store, project, id, note)?)
        }
        MissionAction::Approve {
            mission: id,
            proposal_sha256,
            note,
        } => {
            confirm(&app, format!("Approve mission {id} in project {project}?\nProposal SHA-256: {proposal_sha256}\nReason: {note}")).await?;
        }
        _ => {}
    }
    let endpoint = owner.local_research()?.endpoint();
    let task = start(
        &app,
        &owner,
        project,
        &session_id,
        "Research mission action",
    )?;
    let result = async {
        let store = &owner.store;
        match action {
            MissionAction::PlanEmg(data) => {
                let (model, _) = owner.session_model(project, &session_id)?;
                encode(&emg::make_plan(store, project, &model, data)?)
            }
            MissionAction::Propose {
                title,
                overall,
                planner,
                candidates,
                max_iterations,
                timeout_seconds,
            } => {
                if !(1..=4).contains(&candidates.len()) {
                    return Err(EngineError::new(
                        "invalid_plan",
                        "Select one to four numeric candidates.",
                    ));
                }
                let versions = candidates
                    .iter()
                    .map(|p| plan_version(store, project, p))
                    .collect::<Result<Vec<_>>>()?;
                let id = mission::create(
                    store,
                    project,
                    mission::NewMission {
                        title: &title,
                        overall: &overall,
                        planner: &planner,
                        candidates: &versions,
                        max_iterations,
                        budget_seconds: timeout_seconds,
                    },
                )?;
                let event = store.journal().record_event(
                    &session_id,
                    &task.run,
                    "mission.created",
                    &json!({"mission":id}),
                )?;
                emit_to_native(app.clone())(project, &event);
                encode(&mission::propose(store, project, &id, endpoint, &task.cancel).await?)
            }
            MissionAction::Approve {
                mission: id,
                proposal_sha256,
                note,
            } => encode(&mission::approve(
                store,
                project,
                &id,
                &proposal_sha256,
                &note,
            )?),
            MissionAction::Run { mission: id } => {
                encode(&mission::advance(store, project, &id, endpoint, &task.cancel).await?)
            }
            MissionAction::Next { mission: id } => {
                encode(&mission::propose(store, project, &id, endpoint, &task.cancel).await?)
            }
            MissionAction::Status { .. } | MissionAction::Stop { .. } => unreachable!(),
        }
    }
    .await;
    finish(&app, project, &task, "Research mission", result)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn native_paper_write(
    app: AppHandle,
    project_id: String,
    session_id: String,
    plan: Pin,
    planner: String,
    writer: String,
    reviewer: String,
    plotter: Option<String>,
    title: String,
    sources: Vec<Pin>,
    revise_on_rejection: bool,
) -> Result<writing::Output> {
    let owner = host(&app)?;
    let project = &project_id;
    require_selection(&owner.store, project, &session_id)?;
    let version = plan_version(&owner.store, project, &plan)?;
    if sources.len() > 8 {
        return Err(EngineError::new(
            "source_limit",
            "Select at most eight source editions.",
        ));
    }
    let mut pins = Vec::new();
    for pin in &sources {
        pin.open(&owner.store, project)?;
        pins.push((pin.name.as_str(), pin.version));
    }
    let local_provider = owner.local_research()?;
    let (model, _) = owner.session_model(project, &session_id)?;
    let task = start(
        &app,
        &owner,
        project,
        &session_id,
        "Write and independently review the selected research plan",
    )?;
    let result = writing::orchestrate(
        &owner.store,
        local_provider,
        writing::Input {
            project,
            plan_version: version,
            title: &title,
            model: &model,
            planner: &planner,
            writer: &writer,
            reviewer: &reviewer,
            plotter: plotter.as_deref(),
            sources: &pins,
            timeout: Duration::from_secs(300),
            revise_on_rejection,
        },
        task.cancel.clone(),
    )
    .await;
    finish(&app, project, &task, "Manuscript workflow", result)
}

#[derive(Serialize)]
pub(crate) struct Exported {
    files: Vec<Receipt>,
}

#[tauri::command]
pub(crate) async fn native_paper_export(
    app: AppHandle,
    project_id: String,
    session_id: String,
    receipt: Pin,
    compile: bool,
) -> Result<Exported> {
    let owner = host(&app)?;
    require_selection(&owner.store, &project_id, &session_id)?;
    receipt.open(&owner.store, &project_id)?;
    if compile {
        confirm(&app,format!("Compile the reviewed edition {}@{} with the configured local {} executable?\nSHA-256: {}",receipt.name,receipt.version,athena_research::manuscript::compiler_name()?,receipt.sha256)).await?;
    }
    let task = start(
        &app,
        &owner,
        &project_id,
        &session_id,
        "Export the selected reviewed manuscript edition",
    )?;
    let project = project_id.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let files = writing::export::publish_bundle(&owner.store, &project, &receipt, compile)?;
        Ok(Exported { files })
    })
    .await
    .map_err(|_| EngineError::new("export_failed", "The export worker stopped."))
    .and_then(|r| r);
    finish(
        &app,
        &project_id,
        &task,
        "Reviewed manuscript export published",
        result,
    )
}
