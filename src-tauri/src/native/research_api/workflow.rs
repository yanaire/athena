//! Operator-initiated workflows scoped to the selected native conversation.
use super::super::{emit_to_native, host, NativeHost, ProviderRoute, Reservation, Result, WINDOW};
use crate::native::team::{ResearchScope, Scope};
use athena_core::EngineError;
use athena_research::{
    emg::{self, Hypothesis, Pin},
    mission, trial, writing,
};
use athena_storage::{publication::Receipt, BoundModel, DesktopStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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

#[allow(clippy::too_many_arguments)]
fn start_scoped(
    app: &AppHandle,
    owner: &std::sync::Arc<NativeHost>,
    project: &str,
    session: &str,
    label: &str,
    scope: &ResearchScope,
    slots: usize,
    provider_profile_id: Option<&str>,
) -> Result<Reservation> {
    require_selection(&owner.store, project, session)?;
    scope.recheck(owner, project, session)?;
    let task = owner.reserve_slots(session, slots, provider_profile_id)?;
    let event = scope.begin_run(&owner.store, project, session, &task.run, label)?;
    emit_to_native(app.clone())(project, &event);
    Ok(task)
}

pub(in crate::native) fn supports_research_receipts(provider_id: &str) -> bool {
    // The research crate still verifies isolated run receipts against this adapter.
    provider_id == "ollama"
}

pub(in crate::native) async fn prepare_research_provider(
    owner: &NativeHost,
    project: &str,
    session: &str,
    scope: &ResearchScope,
    requires_tools: bool,
) -> Result<(ProviderRoute, BoundModel)> {
    let mut route = owner.active_provider()?;
    let provider_id = route.provider().adapter().id();
    scope.authorize_provider(provider_id)?;
    if !supports_research_receipts(provider_id) {
        return Err(EngineError::new(
            "research_receipt_provider_unsupported",
            "The research receipt verifier does not yet support this provider.",
        ));
    }
    let selected = owner.session_model(&route, project, session)?;
    let caps = route.model_capabilities(&selected.model).await?;
    if requires_tools && !(selected.tools && caps.model_tools_verified()) {
        return Err(EngineError::new(
            "unsupported_capability",
            "The selected provider model must support tool calling for the numeric trial.",
        ));
    }
    route.prepare_model(&selected).await?;
    Ok((route, selected))
}

fn require_mission_model(selected: &str, candidate: Option<&str>) -> Result<()> {
    if candidate != Some(selected) {
        return Err(EngineError::new(
            "model_binding_changed",
            "Select the configured model used by the frozen numeric mission.",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum WorkflowStage {
    Emg,
    Plan,
    Mission,
    Paper,
}

#[derive(Serialize)]
struct NextAction {
    kind: &'static str,
    receipt: Receipt,
    #[serde(skip_serializing_if = "Option::is_none")]
    analysis: Option<Receipt>,
}

fn continuation(
    store: &DesktopStore,
    project: &str,
    stage: WorkflowStage,
    output: &Value,
    editions: &[Receipt],
) -> Option<NextAction> {
    // Only host commands that completed the corresponding stage may advertise an action.
    // A matching filename from an ordinary publication is insufficient.
    let known = |value: &Value| -> Option<Receipt> {
        let pin: Receipt = serde_json::from_value(value.clone()).ok()?;
        editions
            .iter()
            .find(|r| **r == pin && r.project == project)
            .cloned()
    };
    let mut analysis = None;
    let (kind, target) = match stage {
        WorkflowStage::Emg => (
            "register_hypothesis",
            known(&output["metrics"]).filter(|r| r.name == "emg-metrics.json"),
        ),
        WorkflowStage::Plan => (
            "propose_mission",
            known(output).filter(|r| r.name == "experiment-plan.json"),
        ),
        WorkflowStage::Mission => {
            let manifest = known(&output["manifest"]["receipt"]);
            match output["phase"].as_str() {
                Some("approval_required") => ("review_proposal", manifest),
                Some("approved") => ("run_approved", manifest),
                Some("goal_met" | "iteration_limit" | "next_available") => {
                    let checkpoint = &output["iterations"].as_array()?.last()?["checkpoint"];
                    let assessed = &checkpoint["data"]["assessed"];
                    if assessed["reproduced"] != true {
                        return None;
                    }
                    let input = known(&assessed["input"])?;
                    let (frozen, plan) = trial::load_plan(store, project, input.version).ok()?;
                    if frozen != input {
                        return None;
                    }
                    if let Some(origin) = plan.emg_origin {
                        let (verified, bytes) =
                            Pin::from(&origin.analysis).open(store, project).ok()?;
                        let metrics: Value = serde_json::from_slice(&bytes).ok()?;
                        if verified != origin.analysis
                            || metrics["schema_version"] != 1
                            || metrics["input"] != json!(origin.dataset)
                            || verified.name != "emg-metrics.json"
                            || verified.media_type != "application/json"
                        {
                            return None;
                        }
                        analysis = Some(verified);
                    }
                    ("continue_manuscript", known(&checkpoint["receipt"]))
                }
                _ => return None,
            }
        }
        WorkflowStage::Paper => {
            if !matches!(
                output["status"].as_str(),
                Some("rejected" | "human_review_required")
            ) {
                return None;
            }
            let (Some(receipt), Some(draft)) =
                (known(&output["receipt"]), known(&output["latest_draft"]))
            else {
                return None;
            };
            let (_, bytes) = Pin::from(&receipt).open(store, project).ok()?;
            let record: Value = serde_json::from_slice(&bytes).ok()?;
            if record["draft_claims_verified"] != false
                || known(&record["reviewed_draft"]).as_ref() != Some(&draft)
            {
                return None;
            }
            ("review_manuscript", Some(receipt))
        }
    };
    target.map(|receipt| NextAction {
        kind,
        receipt,
        analysis,
    })
}

pub(in crate::native) fn finish<T: Serialize>(
    app: &AppHandle,
    project: &str,
    task: &Reservation,
    label: &str,
    result: Result<T>,
) -> Result<T> {
    finish_stage(app, project, task, label, result, None)
}

fn finish_stage<T: Serialize>(
    app: &AppHandle,
    project: &str,
    task: &Reservation,
    label: &str,
    result: Result<T>,
    stage: Option<WorkflowStage>,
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
        let summary = if value.pointer("/literature/error").is_some() {
            format!("{label}. The public literature search failed. No sources were retrieved.")
        } else if let Some(count) = value.pointer("/literature/count").and_then(Value::as_u64) {
            format!("{label}. Literature search returned {count} records.")
        } else if let Some(status) = value["status"].as_str() {
            format!("{label}: {status}.")
        } else if let Some(phase) = value["phase"].as_str() {
            format!("{label}: {phase}.")
        } else {
            label.to_owned()
        };
        let mut receipt = json!({"editions":editions});
        if let Some(stage) = stage {
            if let Some(next) = continuation(&task.host.store, project, stage, &value, &editions) {
                receipt["next"] = json!(next);
            }
        }
        let event = journal.complete(
            &task.session,
            &task.run,
            &[],
            &json!({"summary":summary,"workflowReceipt":receipt}),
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

fn research_prompt<'a>(goal: Option<&'a str>, fallback: &'a str) -> Result<&'a str> {
    let prompt = goal.unwrap_or(fallback);
    if prompt.trim().is_empty() || prompt.len() > 16 * 1024 || prompt.contains('\0') {
        return Err(EngineError::new(
            "invalid_prompt",
            "Enter a research request of at most 16 KiB.",
        ));
    }
    Ok(prompt)
}

#[path = "emg_tasks.rs"]
mod emg_tasks;
#[path = "paper_tasks.rs"]
mod paper_tasks;

// Keep the existing named IPC parameters so earlier clients can omit the collaboration scope.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn native_emg_analyze(
    app: AppHandle,
    project_id: String,
    session_id: String,
    source: Pin,
    synthetic: bool,
    literature_query: Option<String>,
    user_goal: Option<String>,
    scope: Option<super::super::team::Scope>,
) -> Result<EmgResult> {
    let goal = research_prompt(
        user_goal.as_deref(),
        "Analyze the selected condition-labelled EMG CSV",
    )?;
    let owner = host(&app)?;
    require_selection(&owner.store, &project_id, &session_id)?;
    owner.research_scope(&project_id, &session_id, scope.as_ref())?;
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
    if scope.is_none() {
        // Previous IPC clients could start an operator study before opening the team registry.
        require_selection(&owner.store, &project_id, &session_id)?;
        owner.store.ensure_default_team(&project_id)?;
    }
    let scope = owner.research_scope(&project_id, &session_id, scope.as_ref())?;
    let chief;
    let lead = match &scope.lead {
        Some(profile) => profile,
        None => {
            chief = owner.store.bot(&project_id, "chief")?;
            &chief
        }
    };
    if !lead.enabled {
        return Err(EngineError::new(
            "bot_disabled",
            "The research lead is disabled.",
        ));
    }
    let concurrent_tools = 1 + usize::from(literature_query.is_some());
    let task = start_scoped(
        &app,
        &owner,
        &project_id,
        &session_id,
        goal,
        &scope,
        concurrent_tools,
        None,
    )?;
    let deadline = tokio::time::Instant::now() + scope.timeout;
    let result = async {
        let stage = owner.store.journal().record_event(
            &session_id,
            &task.run,
            "workflow.started",
            &json!({"stage":"emg_analysis","source":source}),
        )?;
        emit_to_native(app.clone())(&project_id, &stage);
        let emit = |event: &athena_core::Event| emit_to_native(app.clone())(&project_id, event);
        let parent = emg_tasks::Parent {
            store: &owner.store,
            project: &project_id,
            session: &session_id,
            run: &task.run,
            emit: &emit,
        };
        let analysis_job = emg_tasks::Task::start(
            &parent,
            lead,
            scope.delegate("data-analyst"),
            emg_tasks::Operation::EmgAnalysis,
        )?;
        let literature_job = if let Some(query) = literature_query {
            let job = emg_tasks::Task::start(
                &parent,
                lead,
                scope.delegate("paper-explorer"),
                emg_tasks::Operation::LiteratureSearch,
            )?;
            Some((query, job))
        } else {
            None
        };
        let (analysis, literature) = tokio::join!(
            analysis_job.measure(&task, source, synthetic, deadline),
            emg_tasks::search_literature(literature_job, &task, deadline)
        );
        let analysis = analysis?;
        let literature = literature?;
        Ok(EmgResult {
            analysis,
            literature,
        })
    }
    .await;
    finish_stage(
        &app,
        &project_id,
        &task,
        "EMG condition metrics and numerical cross-check published",
        result,
        Some(WorkflowStage::Emg),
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
    timeout_seconds: Option<u64>,
    max_tokens: Option<u64>,
    scope: Option<Scope>,
) -> Result<Value> {
    let owner = host(&app)?;
    let project = project_id.as_str();
    require_selection(&owner.store, project, &session_id)?;
    owner.require_research_session_actor(project, &session_id, scope.as_ref())?;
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
    let approved = owner.research_scope(project, &session_id, scope.as_ref())?;
    if let MissionAction::Approve {
        mission: id,
        proposal_sha256,
        note,
    } = &action
    {
        let task = start_scoped(
            &app,
            &owner,
            project,
            &session_id,
            "Research mission action",
            &approved,
            1,
            None,
        )?;
        return finish_stage(
            &app,
            project,
            &task,
            "Research mission",
            mission::approve(&owner.store, project, id, proposal_sha256, note)
                .and_then(|status| encode(&status)),
            Some(WorkflowStage::Mission),
        );
    }
    let limits = approved.for_inference(&owner, timeout_seconds, max_tokens, 600)?;
    let trial = matches!(&action, MissionAction::Run { .. });
    let (route, selected) = if matches!(&action, MissionAction::PlanEmg(_)) {
        let route = owner.active_provider()?;
        let selected = owner.session_model(&route, project, &session_id)?;
        (route, selected)
    } else {
        prepare_research_provider(&owner, project, &session_id, &approved, trial).await?
    };
    if let MissionAction::Run { mission } | MissionAction::Next { mission } = &action {
        let frozen = encode(&mission::status(&owner.store, project, mission)?)?;
        require_mission_model(
            &selected.model,
            frozen["manifest"]["data"]["model"].as_str(),
        )?;
    }
    let provider = limits.bind(route.provider().adapter());
    let task = {
        let _edit = owner.provider_edit()?;
        owner.require_active_provider(&route)?;
        owner.require_project_model(&route, project, &session_id, &selected)?;
        start_scoped(
            &app,
            &owner,
            project,
            &session_id,
            "Research mission action",
            &approved,
            1,
            route.profile_id(),
        )?
    };
    let stage = if matches!(&action, MissionAction::PlanEmg(_)) {
        WorkflowStage::Plan
    } else {
        WorkflowStage::Mission
    };
    let result = async {
        let store = &owner.store;
        match action {
            MissionAction::PlanEmg(data) => {
                approved.require_actor(&data.worker, None)?;
                approved.require_actor(&data.reviewer, None)?;
                encode(&emg::make_plan(store, project, &selected.model, data)?)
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
                approved.require_actor(&overall, None)?;
                approved.require_actor(&planner, None)?;
                for version in &versions {
                    let (_, plan) = trial::load_plan(store, project, *version)?;
                    require_mission_model(&selected.model, Some(&plan.input.model))?;
                    approved.require_actor(&plan.input.worker, Some(plan.worker_revision))?;
                    approved.require_actor(&plan.input.reviewer, Some(plan.reviewer_revision))?;
                }
                let id = mission::create(
                    store,
                    project,
                    mission::NewMission {
                        title: &title,
                        overall: &overall,
                        planner: &planner,
                        candidates: &versions,
                        max_iterations,
                        budget_seconds: timeout_seconds.min(limits.timeout.as_secs()),
                    },
                )?;
                let event = store.journal().record_event(
                    &session_id,
                    &task.run,
                    "mission.created",
                    &json!({"mission":id}),
                )?;
                emit_to_native(app.clone())(project, &event);
                encode(
                    &mission::propose_authorized(
                        store,
                        project,
                        &id,
                        &provider,
                        &task.cancel,
                        |id, revision| approved.require_actor(id, Some(revision)),
                    )
                    .await?,
                )
            }
            MissionAction::Run { mission: id } => encode(
                &mission::advance_authorized(
                    store,
                    project,
                    &id,
                    &provider,
                    &task.cancel,
                    |id, revision| approved.require_actor(id, Some(revision)),
                )
                .await?,
            ),
            MissionAction::Next { mission: id } => encode(
                &mission::propose_authorized(
                    store,
                    project,
                    &id,
                    &provider,
                    &task.cancel,
                    |id, revision| approved.require_actor(id, Some(revision)),
                )
                .await?,
            ),
            MissionAction::Status { .. }
            | MissionAction::Stop { .. }
            | MissionAction::Approve { .. } => unreachable!(),
        }
    }
    .await;
    finish_stage(
        &app,
        project,
        &task,
        "Research mission",
        result,
        Some(stage),
    )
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
    timeout_seconds: Option<u64>,
    max_tokens: Option<u64>,
    user_goal: Option<String>,
    scope: Option<Scope>,
) -> Result<writing::Output> {
    let goal = research_prompt(
        user_goal.as_deref(),
        "Write and independently review the selected research plan",
    )?;
    let owner = host(&app)?;
    let project = &project_id;
    require_selection(&owner.store, project, &session_id)?;
    let approved = owner.research_scope(project, &session_id, scope.as_ref())?;
    let limits = approved.for_inference(&owner, timeout_seconds, max_tokens, 300)?;
    for actor in [&planner, &writer, &reviewer]
        .into_iter()
        .chain(plotter.as_ref())
    {
        approved.require_actor(actor, None)?;
    }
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
    let (route, selected) =
        prepare_research_provider(&owner, project, &session_id, &approved, false).await?;
    let provider = limits.bind(route.provider().adapter());
    let task = {
        let _edit = owner.provider_edit()?;
        owner.require_active_provider(&route)?;
        owner.require_project_model(&route, project, &session_id, &selected)?;
        start_scoped(
            &app,
            &owner,
            project,
            &session_id,
            goal,
            &approved,
            1,
            route.profile_id(),
        )?
    };
    let emit = |event: &athena_core::Event| emit_to_native(app.clone())(project, event);
    let parent = emg_tasks::Parent {
        store: &owner.store,
        project,
        session: &session_id,
        run: &task.run,
        emit: &emit,
    };
    let result = writing::orchestrate_observed(
        &owner.store,
        &provider,
        writing::Input {
            project,
            plan_version: version,
            title: &title,
            model: &selected.model,
            planner: &planner,
            writer: &writer,
            reviewer: &reviewer,
            plotter: plotter.as_deref(),
            sources: &pins,
            timeout: limits.timeout,
            revise_on_rejection,
        },
        task.cancel.clone(),
        |id, revision| approved.require_actor(id, Some(revision)),
        &|stage, update| paper_tasks::record(&parent, &plan, approved.lead_id(), stage, update),
    )
    .await;
    finish_stage(
        &app,
        project,
        &task,
        "Manuscript workflow",
        result,
        Some(WorkflowStage::Paper),
    )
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
    scope: Option<Scope>,
) -> Result<Exported> {
    let owner = host(&app)?;
    require_selection(&owner.store, &project_id, &session_id)?;
    let approved = owner.research_scope(&project_id, &session_id, scope.as_ref())?;
    receipt.open(&owner.store, &project_id)?;
    if compile {
        confirm(&app,format!("Compile the reviewed edition {}@{} with the configured local {} executable?\nSHA-256: {}",receipt.name,receipt.version,athena_research::manuscript::compiler_name()?,receipt.sha256)).await?;
    }
    let task = start_scoped(
        &app,
        &owner,
        &project_id,
        &session_id,
        "Export the selected reviewed manuscript edition",
        &approved,
        1,
        None,
    )?;
    let project = project_id.clone();
    let cancel = task.cancel.clone();
    let deadline = std::time::Instant::now() + approved.timeout;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let files = writing::export::publish_bundle_checked(
            &owner.store,
            &project,
            &receipt,
            compile,
            &|| {
                if cancel.is_cancelled() {
                    return Err(EngineError::new(
                        "cancelled",
                        "Manuscript export was cancelled.",
                    ));
                }
                if std::time::Instant::now() >= deadline {
                    return Err(EngineError::new(
                        "timeout",
                        "The manuscript export reached its time limit.",
                    ));
                }
                Ok(())
            },
        )?;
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

#[cfg(test)]
mod continuation_tests {
    use super::*;

    #[test]
    fn verified_checkpoint_uses_its_frozen_analysis_even_after_a_new_edition() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::native::open_test_store(dir.path());
        store.create_project("study", "Study").unwrap();
        let csv = store
            .publish("study", "recording.csv", "text/csv", None, b"signal")
            .unwrap();
        let publish = |name: &str, value: Value| {
            store
                .publish(
                    "study",
                    name,
                    "application/json",
                    None,
                    &serde_json::to_vec(&value).unwrap(),
                )
                .unwrap()
        };
        let metrics = publish("emg-metrics.json", json!({"schema_version":1,"input":csv}));
        let plan = publish(
            "experiment-plan.json",
            json!({"id":"trial","worker_revision":1,"reviewer_revision":1,
            "emg_origin":{"dataset":csv,"analysis":metrics,"condition":"rest"},
            "input":{"goal":"Measure","units":"mV","synthetic":true,"values":[1.0],"expected_mean":1.0,"tolerance":0.01,"worker":"worker","reviewer":"reviewer","model":"model"}}),
        );
        let checkpoint = publish(
            "mission-test-1-checkpoint.json",
            json!({"assessment":"reproduced"}),
        );
        let result = json!({"phase":"goal_met","iterations":[{"checkpoint":{"receipt":checkpoint,"data":{"assessed":{"input":plan,"reproduced":true}}}}]});
        let latest = publish(
            "emg-metrics.json",
            json!({"schema_version":1,"input":csv,"new":true}),
        );
        assert_ne!(metrics.version, latest.version);
        let validated = vec![plan, checkpoint.clone()];
        let next =
            continuation(&store, "study", WorkflowStage::Mission, &result, &validated).unwrap();
        assert_eq!(next.kind, "continue_manuscript");
        assert_eq!(next.receipt, checkpoint);
        assert_eq!(next.analysis, Some(metrics));
        for field in ["expired", "stopped", "proposal_due"] {
            let mut obsolete = result.clone();
            obsolete["phase"] = json!(field);
            assert!(continuation(
                &store,
                "study",
                WorkflowStage::Mission,
                &obsolete,
                &validated
            )
            .is_none());
        }
        let mut unverified = result.clone();
        unverified["iterations"][0]["checkpoint"]["data"]["assessed"]["reproduced"] = json!(false);
        assert!(continuation(
            &store,
            "study",
            WorkflowStage::Mission,
            &unverified,
            &validated
        )
        .is_none());
        assert!(
            continuation(&store, "other", WorkflowStage::Mission, &result, &validated).is_none()
        );
    }
}
