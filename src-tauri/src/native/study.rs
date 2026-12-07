//! Chat-scoped admission and lifecycle for the native research scheduler.
use super::{
    blobs::scientific_store,
    chat_approval::DesktopApproval,
    chatgpt_oauth, emit_to_native, host,
    provider_settings::{StudyRoute, STUDY_PROBE_TIMEOUT},
    research_api::workflow,
    unavailable, NativeHost, ProviderRoute, Reservation, Result, WINDOW,
};
use athena_core::{
    network::NetworkPolicy,
    research_events::{ResearchEvent, ResearchEventKind},
    v040::SelectionContext,
    EngineError,
};
use athena_research::{
    autonomous::{
        events::{replay_research_events, ResearchEventEmitter},
        study::{
            can_advance, signal,
            state::{Limits, Status, Study},
            Runner,
        },
        tool_discovery::{ToolDescriptorRecord, ToolSearchQuery, ToolSummary},
    },
    intelligence::live::LiveClient,
};
use athena_runtime::CancellationToken;
use athena_storage::{BoundModel, DesktopStore};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
};
use tauri::{AppHandle, Emitter, EventTarget, Manager};

const EVENT: &str = "athena-native-study";
type Scope = (String, String);

struct Running {
    cancel: CancellationToken,
    pause: AtomicBool,
}

#[derive(Default)]
struct Jobs(Mutex<HashMap<Scope, Weak<Running>>>);

fn jobs(app: &AppHandle) -> tauri::State<'_, Jobs> {
    app.manage(Jobs::default());
    app.state::<Jobs>()
}

fn live(app: &AppHandle, project: &str, session: &str) -> Result<Option<Arc<Running>>> {
    Ok(jobs(app)
        .0
        .lock()
        .map_err(|_| unavailable())?
        .get(&(project.into(), session.into()))
        .and_then(Weak::upgrade))
}

#[derive(Serialize)]
pub(crate) struct StudyView {
    study: serde_json::Value,
    live: bool,
    pause_requested: bool,
}

fn view(study: &Study, running: Option<&Running>) -> StudyView {
    use athena_research::autonomous::study::state::Stage;
    let tasks = study
        .tasks
        .iter()
        .map(|task| {
            let output = match task.stage {
                Stage::Discovery => {
                    let records: Vec<_> = task.output["records"].as_array().into_iter().flatten()
                    .map(|record| json!({
                        "title":record["title"],"coverage":record["coverage"],"doi":record["doi"],
                        "edition":record["full_text"].as_object().map(|_| &record["full_text"])
                            .or_else(|| record.pointer("/origins/0/edition"))
                    })).collect();
                    json!({"records":records,"searches":task.output["searches"]})
                }
                Stage::Baseline | Stage::Proposed if study.selection().is_none() => json!({
                    "method":task.output["method_label"],"metrics":task.output["metrics"],
                    "python_version":task.output["python_version"],"failure":task.output["failure"]
                }),
                _ => task.output.clone(),
            };
            json!({"stage":task.stage,"attempt":task.attempt,"output":output,
            "artifacts":if task.stage == Stage::Discovery { &[][..] } else { &task.artifacts[..] }})
        })
        .collect::<Vec<_>>();
    StudyView {
        study: json!({"goal":study.goal,"selection":study.selection(),"model":study.model,
            "provider":if study.provider == chatgpt_oauth::PROVIDER_ID { chatgpt_oauth::PROVIDER_ID } else { "ollama" },
            "budget":{"max_cost_usd":0},"status":study.status,"active":study.active,
            "reason":study.reason,"tasks":tasks,"limits":study.limits,"tokens_used":study.tokens_used,
            "experiments_used":study.experiments_used,"remaining_seconds":study.remaining_seconds(),"attempt":study.attempt()}),
        live: running.is_some(),
        pause_requested: running.is_some_and(|r| r.pause.load(Ordering::Acquire)),
    }
}

fn signal(app: &AppHandle, study: &Study) {
    let _ = app.emit_to(
        EventTarget::webview_window(WINDOW),
        EVENT,
        json!({"projectId":study.project(),"sessionId":study.session()}),
    );
}

#[tauri::command]
pub(crate) async fn native_study_status(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<Option<StudyView>> {
    let owner = host(&app)?;
    owner
        .store
        .require_visible_session(&project_id, &session_id)?;
    let running = live(&app, &project_id, &session_id)?;
    Ok(Study::load(&owner.store, &project_id, &session_id)?
        .map(|study| view(&study, running.as_deref())))
}

#[tauri::command]
pub(crate) async fn native_study_events(
    app: AppHandle,
    project_id: String,
    session_id: String,
    after_seq: Option<u64>,
) -> Result<Vec<ResearchEvent>> {
    let owner = host(&app)?;
    replay_research_events(
        &owner.store,
        &project_id,
        &session_id,
        after_seq.unwrap_or(0),
    )
}

#[tauri::command]
pub(crate) async fn native_study_discover_tools(
    app: AppHandle,
    project_id: String,
    session_id: String,
    goal: Option<String>,
    keyword: Option<String>,
    category: Option<String>,
) -> Result<Vec<ToolSummary>> {
    let catalog = host(&app)?.study_tool_catalog(&app, &project_id, &session_id)?;
    if let Some(goal) = goal.filter(|goal| !goal.trim().is_empty()) {
        return Ok(catalog.recommend_for_goal(&goal));
    }
    let category = category
        .map(|name| serde_json::from_value(serde_json::Value::String(name)))
        .transpose()
        .map_err(|_| {
            EngineError::new("invalid_tool_category", "Unknown research tool category.")
        })?;
    Ok(catalog.search(&ToolSearchQuery {
        keyword,
        category,
        only_available: false,
    }))
}

#[tauri::command]
pub(crate) async fn native_study_inspect_tool(
    app: AppHandle,
    project_id: String,
    session_id: String,
    tool_name: String,
) -> Result<ToolDescriptorRecord> {
    let catalog = host(&app)?.study_tool_catalog(&app, &project_id, &session_id)?;
    Ok(catalog.inspect(&tool_name)?.clone())
}

async fn prepare_ollama(
    owner: &NativeHost,
    project: &str,
    session: &str,
) -> Result<(ProviderRoute, BoundModel)> {
    let mut route = owner.active_provider()?;
    if !route.is_ollama() {
        return Err(EngineError::new(
            "research_local_model_required",
            "Select a locally served Ollama model or sign in to ChatGPT to start autonomous research.",
        ));
    }
    let selected = owner.session_model(&route, project, session)?;
    tokio::time::timeout(STUDY_PROBE_TIMEOUT, async {
        route.model_capabilities(&selected.model).await?;
        route.prepare_model(&selected).await
    })
    .await
    .map_err(|_| EngineError::new("provider_timeout", "Ollama model check timed out."))??;
    Ok((route, selected))
}

async fn prepare(
    owner: &NativeHost,
    project: &str,
    session: &str,
    checkpoint: Option<&Study>,
    account: impl std::future::Future<Output = std::result::Result<Option<&'static str>, String>>,
) -> Result<(StudyRoute, BoundModel)> {
    workflow::require_selection(&owner.store, project, session)?;
    owner.store.require_session_lead(project, session, None)?;
    let unavailable =
        if checkpoint.is_some_and(|study| study.provider == chatgpt_oauth::PROVIDER_ID) {
            EngineError::new(
                "chatgpt_oauth_required",
                "Sign in to ChatGPT to resume this study.",
            )
        } else {
            match prepare_ollama(owner, project, session).await {
                Ok((route, selected)) => {
                    if checkpoint.is_some_and(|study| {
                        study.provider != route.binding() || study.model != selected.model
                    }) {
                        return Err(binding_changed());
                    }
                    return Ok((StudyRoute::Ollama(route), selected));
                }
                Err(err)
                    if checkpoint.is_some()
                        || matches!(err.code, "storage_error" | "native_unavailable") =>
                {
                    return Err(err)
                }
                Err(err) => err,
            }
        };
    let default_model = account
        .await
        .map_err(|message| EngineError::new("chatgpt_oauth_status", message))?
        .ok_or(unavailable)?;
    let model = checkpoint.map_or(default_model, |study| study.model.as_str());
    let route = ProviderRoute::chatgpt_oauth(model);
    let caps = route.model_capabilities(model).await?;
    let selected = BoundModel {
        model: model.to_owned(),
        tools: caps.model_tools_verified(),
        reasoning_level: None,
    };
    Ok((route, selected))
}

fn binding_changed() -> EngineError {
    EngineError::new(
        "model_binding_changed",
        "Select the original model profile to continue this study.",
    )
}

impl StudyRoute {
    fn inference_notice(&self) -> String {
        match self {
            Self::Ollama(_) => "Athena uses a local Ollama model.".into(),
            Self::ChatGptOAuth { default_model, .. } => format!(
                "Athena uses your signed-in ChatGPT account ({default_model}). Study prompts, literature excerpts and analysis summaries will be sent to ChatGPT."
            ),
        }
    }

    pub(super) async fn reserve(
        &self,
        owner: &Arc<NativeHost>,
        project: &str,
        session: &str,
        selected: &BoundModel,
    ) -> Result<Reservation> {
        if let Self::ChatGptOAuth { provider, .. } = self {
            if !provider.models().await?.contains(&selected.model) {
                return Err(EngineError::new(
                    "chatgpt_oauth_required",
                    "Check your ChatGPT sign-in and study model.",
                ));
            }
        }
        workflow::require_selection(&owner.store, project, session)?;
        owner.store.require_session_lead(project, session, None)?;
        match self {
            Self::Ollama(route) => {
                owner.reserve_for_provider(route, session, 2, Some((project, selected)))
            }
            Self::ChatGptOAuth { .. } => owner.reserve_with_slots(session, 2),
        }
    }
}

fn record_wave_outcome(
    store: &DesktopStore,
    study: &mut Study,
    events: &ResearchEventEmitter<'_>,
    result: Result<()>,
) -> Result<()> {
    // Runner observes cancellation before dispatch or persists it during a wave.
    if study.status == Status::Ready && result.as_ref().is_err_and(|err| err.code == "cancelled") {
        study.cancel(store)?;
    }
    let kind = match study.status {
        Status::Paused => ResearchEventKind::ResearchPaused,
        Status::Cancelled => ResearchEventKind::ResearchCancelled,
        Status::Completed => ResearchEventKind::ResearchCompleted,
        _ => return result,
    };
    events.emit(kind, None, None, json!({}))?;
    result
}

fn stage_bot(
    stage: athena_research::autonomous::study::state::Stage,
) -> (&'static str, &'static str, &'static str) {
    use athena_research::autonomous::study::state::Stage;
    match stage {
        Stage::Discovery => (
            "paper-explorer",
            "Paper Explorer",
            "Public literature discovery",
        ),
        Stage::Review => ("chief", "Chief", "Evidence synthesis & gap selection"),
        Stage::Design => (
            "engineering-bot",
            "Engineering Bot",
            "Preregistered protocol design",
        ),
        Stage::Baseline | Stage::Proposed => (
            "data-analyst",
            "Data Analyst",
            "Local Python experiment execution",
        ),
        Stage::Verify => (
            "research-verifier",
            "Research Verifier",
            "Fresh-kernel independent verification",
        ),
        Stage::Report => ("chief", "Chief", "Full academic manuscript synthesis"),
    }
}

fn emit_stage_handoff(
    store: &DesktopStore,
    project: &str,
    session: &str,
    run_id: &str,
    observe_tool: &(dyn Fn(&athena_core::Event) + Sync),
    study: &Study,
) {
    let Some(&stage) = study.active.first() else {
        return;
    };
    let (worker_id, bot_name, summary) = stage_bot(stage);
    if let Ok(bot_events) = ResearchEventEmitter::new(
        store,
        project,
        session,
        worker_id,
        run_id,
        Some(observe_tool),
    ) {
        let _ = bot_events.emit(
            ResearchEventKind::ResearchPlanned,
            None,
            None,
            json!({
                "bot": bot_name,
                "workerId": worker_id,
                "stage": stage,
                "summary": summary,
                "attempt": study.attempt(),
            }),
        );
    }
}

fn launch(
    app: AppHandle,
    owner: Arc<NativeHost>,
    route: StudyRoute,
    task: Reservation,
    mut study: Study,
    client: LiveClient,
    continuation: bool,
) -> Result<StudyView> {
    let blobs = study
        .selection()
        .map(|_| scientific_store(&app, &owner))
        .transpose()?;
    let running = Arc::new(Running {
        cancel: task.cancel.clone(),
        pause: AtomicBool::new(false),
    });
    let registry = jobs(&app);
    {
        let mut slots = registry.0.lock().map_err(|_| unavailable())?;
        slots.retain(|_, job| job.strong_count() > 0);
        slots.insert(
            (study.project().into(), study.session().into()),
            Arc::downgrade(&running),
        );
    }
    drop(registry);
    let project = study.project().to_owned();
    let session = study.session().to_owned();
    let journal = owner.store.journal();
    let event = if continuation {
        journal.begin_study_resume(&session, &task.run)?
    } else {
        journal.begin_run(&session, &task.run, &study.goal)?
    };
    emit_to_native(app.clone())(&project, &event);
    if continuation && study.status != Status::Ready {
        let resumed = if study.active.is_empty() {
            study.resume(&owner.store)
        } else {
            study.resume_interrupted(&owner.store)
        };
        if let Err(error) = resumed {
            return workflow::finish(&app, &project, &task, "Autonomous research", Err(error));
        }
    }
    let response = view(&study, Some(&running));

    tauri::async_runtime::spawn(async move {
        let observe_tool =
            |event: &athena_core::Event| emit_to_native(app.clone())(&project, event);
        let runner = Runner {
            store: &owner.store,
            provider: route.adapter(),
            literature: &client,
            run_id: &task.run,
            approval: Arc::new(DesktopApproval(app.clone())),
            blobs: blobs.as_ref(),
            observe_tool: &observe_tool,
        };
        let outcome = async {
            let events = ResearchEventEmitter::new(
                &owner.store, &project, &session, "native-study-runner", &task.run, Some(&observe_tool),
            )?;
            let catalog = owner.study_tool_catalog(&app, &project, &session)?;
            let tool_count = catalog.search(&ToolSearchQuery::default()).len();
            events.emit_tool_discovered(json!({"toolCount": tool_count}))?;
            while can_advance(&study) {
                let scope = &owner.store;
                let result = if running.pause.load(Ordering::Acquire) && !running.cancel.is_cancelled() {
                    study.pause(scope)
                } else {
                    runner.advance(&mut study, &running.cancel, |queries| {
                        let app = app.clone();
                        let project = project.clone();
                        let session = session.clone();
                        async move {
                            workflow::require_selection(scope, &project, &session)?;
                            workflow::confirm(&app, format!(
                                "Send these model-generated search phrases to public literature providers?\n\n{}",
                                queries.join("\n")
                            )).await?;
                            workflow::require_selection(scope, &project, &session)
                        }
                    }, |study| {
                        emit_stage_handoff(scope, &project, &session, &task.run, &observe_tool, study);
                        signal(&app, study);
                    }).await
                };
                record_wave_outcome(scope, &mut study, &events, result)?;
            }
            if study.status == Status::Blocked {
                return Err(EngineError::new("research_blocked", study.reason.as_deref().unwrap_or("Research is blocked.")));
            }
            let files = study.tasks.iter().filter(|stage| stage.stage == athena_research::autonomous::study::state::Stage::Report)
                .flat_map(|stage| &stage.artifacts).collect::<Vec<_>>();
            if !files.is_empty() {
                if let Ok(sel) = owner.store.selection() {
                    let project_name = sel.projects.iter().find(|p| p.id == project).map(|p| p.name.clone()).unwrap_or_else(|| "Research Project".into());
                    let session_name = sel.sessions.iter().find(|s| s.id == session).map(|s| s.name.clone()).unwrap_or_else(|| "Conversation".into());
                    let mut exported = Vec::new();
                    for receipt in &files {
                        if let Ok((_, bytes)) = owner.store.publication(&project, &receipt.name, receipt.version) {
                            exported.push((receipt.name.clone(), bytes));
                        }
                    }
                    let _ = super::local_workspace::sync_study_artifacts(&app, &project, &project_name, &session, &session_name, &exported);
                }
            }
            Ok(json!({"status":study.status,"files":files}))
        }.await;
        let _ = workflow::finish(&app, &project, &task, "Autonomous research", outcome);
        drop(task);
        drop(running);
        signal(&app, &study);
    });
    Ok(response)
}

#[tauri::command]
pub(crate) async fn native_study_start(
    app: AppHandle,
    project_id: String,
    session_id: String,
    goal: String,
    selection: Option<SelectionContext>,
) -> Result<StudyView> {
    let owner = host(&app)?;
    let (route, selected) = prepare(
        &owner,
        &project_id,
        &session_id,
        None,
        chatgpt_oauth::current_model(),
    )
    .await?;
    if Study::load(&owner.store, &project_id, &session_id)?.is_some() {
        return Err(EngineError::new(
            "study_exists",
            "This conversation already has a study. Open its progress or start a new conversation.",
        ));
    }
    let policy = if let Some(selection) = &selection {
        signal::resolve(&scientific_store(&app, &owner)?, &project_id, selection)?;
        "Use the selected recording edition for local RMS analysis? This selection provides no movement labels for classification."
    } else {
        "Start with synthetic data? No recording was selected. Classification results will apply to the generated data only."
    };
    workflow::confirm(&app, format!("{policy} {} Athena will separately ask before sending search phrases to public providers.", route.inference_notice())).await?;
    let client = LiveClient::new(&NetworkPolicy::from_env()?)?;
    let task = route
        .reserve(&owner, &project_id, &session_id, &selected)
        .await?;
    let limits = match &route {
        StudyRoute::ChatGptOAuth { .. } => Limits {
            seconds: 900,
            tokens: 200_000,
            experiments: 4,
        },
        StudyRoute::Ollama(_) => Limits::default(),
    };
    let study = Study::create_with_selection(
        &owner.store,
        &project_id,
        &session_id,
        &goal,
        route.binding(),
        &selected.model,
        limits,
        selection,
    )?;
    launch(app, owner, route, task, study, client, false)
}

#[tauri::command]
pub(crate) async fn native_study_resume(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<StudyView> {
    let owner = host(&app)?;
    let checkpoint = require_study(&owner, &project_id, &session_id)?;
    let (route, selected) = prepare(
        &owner,
        &project_id,
        &session_id,
        Some(&checkpoint),
        chatgpt_oauth::current_model(),
    )
    .await?;
    let message = if checkpoint.active.is_empty() {
        "Continue this checkpoint with the original data and model?"
    } else {
        "Retry the interrupted research task using the original data? The prior task may have run. Existing artifacts and budget charges are retained."
    };
    workflow::confirm(&app, format!("{message} {}", route.inference_notice())).await?;
    let client = LiveClient::new(&NetworkPolicy::from_env()?)?;
    let task = route
        .reserve(&owner, &project_id, &session_id, &selected)
        .await?;
    let study = require_study(&owner, &project_id, &session_id)?;
    if study.provider != route.binding() || study.model != selected.model {
        return Err(binding_changed());
    }
    launch(app, owner, route, task, study, client, true)
}

fn require_study(owner: &NativeHost, project: &str, session: &str) -> Result<Study> {
    workflow::require_selection(&owner.store, project, session)?;
    Study::load(&owner.store, project, session)?
        .ok_or_else(|| EngineError::new("study_missing", "This conversation has no saved study."))
}

#[tauri::command]
pub(crate) async fn native_study_pause(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<StudyView> {
    let owner = host(&app)?;
    let mut study = require_study(&owner, &project_id, &session_id)?;
    let running = live(&app, &project_id, &session_id)?;
    if let Some(running) = &running {
        running.pause.store(true, Ordering::Release);
    } else {
        study.pause(&owner.store)?;
    }
    Ok(view(&study, running.as_deref()))
}

#[tauri::command]
pub(crate) async fn native_study_cancel(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<StudyView> {
    let owner = host(&app)?;
    let mut study = require_study(&owner, &project_id, &session_id)?;
    let running = live(&app, &project_id, &session_id)?;
    if let Some(running) = &running {
        running.cancel.cancel();
    } else {
        study.cancel(&owner.store)?;
    }
    Ok(view(&study, running.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use athena_research::autonomous::study::cancelled;

    #[test]
    fn chatgpt_oauth_fallback_keeps_project_pins_and_resumes_the_checkpoint_model() {
        tauri::async_runtime::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let owner = NativeHost::open(
                &dir.path().join("private/workspace.sqlite"),
                super::super::test_storage_helper(),
                "http://127.0.0.1:1",
            )
            .unwrap();
            owner.store.create_project("p", "Project").unwrap();
            owner.store.create_session("p", "s", "Study").unwrap();
            let account = || std::future::ready(Ok(Some("gpt-6-luna")));

            // Start with no project model, then with an unreachable local model.
            let (route, model) = prepare(&owner, "p", "s", None, account()).await.unwrap();
            assert_eq!(route.binding(), "chatgpt_oauth");
            assert_eq!(model.model, "gpt-6-luna");
            assert!(route
                .inference_notice()
                .contains("signed-in ChatGPT account (gpt-6-luna)"));
            owner.store.select_model("p", "local-model", false).unwrap();
            let (route, _) = prepare(&owner, "p", "s", None, account()).await.unwrap();
            assert_eq!(route.binding(), "chatgpt_oauth");
            assert_eq!(
                owner.store.session_model("p", "s").unwrap().0,
                "local-model"
            );
            assert!(
                prepare(&owner, "p", "s", None, std::future::ready(Ok(None)))
                    .await
                    .is_err()
            );

            let checkpoint = Study::create(
                &owner.store,
                "p",
                "s",
                "Test",
                route.binding(),
                "o3",
                Limits::default(),
            )
            .unwrap();
            let (_, model) = prepare(&owner, "p", "s", Some(&checkpoint), account())
                .await
                .unwrap();
            assert_eq!(model.model, "o3");
            let signed_out = prepare(
                &owner,
                "p",
                "s",
                Some(&checkpoint),
                std::future::ready(Ok(None)),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(signed_out.code, "chatgpt_oauth_required");

            owner.store.create_session("p", "other", "Other").unwrap();
            let error = prepare(&owner, "p", "s", None, account())
                .await
                .err()
                .unwrap();
            assert_eq!(error.code, "research_selection_changed");
        });
    }

    #[test]
    fn cancellation_before_or_during_dispatch_records_one_committed_transition() {
        let tmp = tempfile::tempdir().unwrap();
        let store = crate::native::open_test_store(tmp.path());
        store.create_project("lab", "Lab").unwrap();
        for (session, in_flight) in [("before", false), ("during", true)] {
            store.create_session("lab", session, session).unwrap();
            let mut study = Study::create(
                &store,
                "lab",
                session,
                "Study signals",
                "local",
                "model",
                Limits::default(),
            )
            .unwrap();
            store
                .journal()
                .begin_run(session, session, "Study")
                .unwrap();
            let events = ResearchEventEmitter::new(
                &store,
                "lab",
                session,
                "native-study-runner",
                session,
                None,
            )
            .unwrap();
            if in_flight {
                study.start(&store).unwrap();
                study.cancel(&store).unwrap();
            }
            assert_eq!(
                record_wave_outcome(&store, &mut study, &events, Err(cancelled()))
                    .unwrap_err()
                    .code,
                "cancelled"
            );
            assert_eq!(
                Study::load(&store, "lab", session).unwrap().unwrap().status,
                Status::Cancelled
            );
            let replay = replay_research_events(&store, "lab", session, 0).unwrap();
            assert_eq!(replay.len(), 1);
            assert_eq!(replay[0].kind, ResearchEventKind::ResearchCancelled);
        }
    }
}
