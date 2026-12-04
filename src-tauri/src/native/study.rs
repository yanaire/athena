//! Chat-scoped admission and lifecycle for the native research scheduler.
use super::{
    emit_to_native, host, research_api::workflow, unavailable, NativeHost, ProviderRoute,
    Reservation, Result, WINDOW,
};
use athena_core::{network::NetworkPolicy, EngineError};
use athena_research::{
    autonomous::study::{
        can_advance,
        state::{Limits, Status, Study},
        Runner,
    },
    intelligence::live::LiveClient,
};
use athena_runtime::CancellationToken;
use athena_storage::BoundModel;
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
                Stage::Baseline | Stage::Proposed => json!({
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
        study: json!({"goal":study.goal,"model":study.model,"status":study.status,"active":study.active,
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

async fn prepare(
    owner: &NativeHost,
    project: &str,
    session: &str,
) -> Result<(ProviderRoute, BoundModel)> {
    workflow::require_selection(&owner.store, project, session)?;
    let mut route = owner.active_provider()?;
    if !route.is_ollama() {
        return Err(EngineError::new(
            "research_local_model_required",
            "Select a locally served Ollama model for autonomous research. This workflow has a zero external inference cost budget.",
        ));
    }
    let selected = owner.session_model(&route, project, session)?;
    route.model_capabilities(&selected.model).await?;
    route.prepare_model(&selected).await?;
    Ok((route, selected))
}

fn launch(
    app: AppHandle,
    owner: Arc<NativeHost>,
    route: ProviderRoute,
    task: Reservation,
    mut study: Study,
    client: LiveClient,
    continuation: bool,
) -> Result<StudyView> {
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
    let response = view(&study, Some(&running));
    let project = study.project().to_owned();
    let session = study.session().to_owned();
    let journal = owner.store.journal();
    let event = if continuation {
        journal.begin_study_resume(&session, &task.run)?
    } else {
        journal.begin_run(&session, &task.run, &study.goal)?
    };
    emit_to_native(app.clone())(&project, &event);

    tauri::async_runtime::spawn(async move {
        let runner = Runner {
            store: &owner.store,
            provider: route.provider().adapter(),
            literature: &client,
        };
        let outcome = async {
            while can_advance(&study) {
                if running.cancel.is_cancelled() {
                    study.cancel(&owner.store)?;
                    return Err(athena_research::autonomous::study::cancelled());
                }
                if running.pause.load(Ordering::Acquire) {
                    study.pause(&owner.store)?;
                    break;
                }
                let scope = &owner.store;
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
                }, |study| signal(&app, study)).await?;
            }
            if study.status == Status::Blocked {
                return Err(EngineError::new("research_blocked", study.reason.as_deref().unwrap_or("Research is blocked.")));
            }
            let files = study.tasks.iter().filter(|stage| stage.stage == athena_research::autonomous::study::state::Stage::Report)
                .flat_map(|stage| &stage.artifacts).collect::<Vec<_>>();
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
) -> Result<StudyView> {
    let owner = host(&app)?;
    let (route, selected) = prepare(&owner, &project_id, &session_id).await?;
    if Study::load(&owner.store, &project_id, &session_id)?.is_some() {
        return Err(EngineError::new(
            "study_exists",
            "This conversation already has a study. Open its progress or start a new conversation.",
        ));
    }
    workflow::confirm(&app, "Start a study using your local Ollama model and Athena's built-in Python experiment code? Athena will ask separately before sending generated search phrases to public providers.".into()).await?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let client = LiveClient::new(&NetworkPolicy::from_env()?)?;
    let task =
        owner.reserve_for_provider(&route, &session_id, 2, Some((&project_id, &selected)))?;
    let study = Study::create(
        &owner.store,
        &project_id,
        &session_id,
        &goal,
        route.binding(),
        &selected.model,
        Limits::default(),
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
    let (route, selected) = prepare(&owner, &project_id, &session_id).await?;
    workflow::confirm(&app, "Continue this checkpoint with the selected local model and Athena's built-in Python experiment code?".into()).await?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let client = LiveClient::new(&NetworkPolicy::from_env()?)?;
    let task =
        owner.reserve_for_provider(&route, &session_id, 2, Some((&project_id, &selected)))?;
    let mut study = require_study(&owner, &project_id, &session_id)?;
    if study.provider != route.binding() || study.model != selected.model {
        return Err(EngineError::new(
            "model_binding_changed",
            "Select the original model profile to continue this study.",
        ));
    }
    if study.status != Status::Ready {
        study.resume(&owner.store)?;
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
