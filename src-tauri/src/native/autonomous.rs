//! Optimize runs in the selected conversation. Model selection is resolved
//! against the host's configured provider. The renderer supplies no endpoint.
use super::{host, unavailable, NativeHost, Reservation, Result};
use athena_core::EngineError;
use athena_research::autonomous::*;
use athena_runtime::CancellationToken;
use athena_storage::publication::Receipt;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, Weak},
};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex as AsyncMutex;

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_mission", message)
}

#[derive(Default)]
struct Slot {
    // Only mutations wait for an iteration boundary. Reads and Stop remain
    // responsive during a provider call.
    boundary: AsyncMutex<()>,
    active: Mutex<Option<Reservation>>,
}

impl Slot {
    fn reservation(&self) -> Result<MutexGuard<'_, Option<Reservation>>> {
        self.active.lock().map_err(|_| unavailable())
    }
}

type ScopeKey = (String, String, String);
#[derive(Default)]
struct Missions(Mutex<HashMap<ScopeKey, Weak<Slot>>>);

struct Owned {
    host: Arc<NativeHost>,
    project: String,
    session: String,
    scope: MissionScope,
    slot: Arc<Slot>,
}

impl Owned {
    fn open(app: &AppHandle, project: String, session: String, id: String) -> Result<Self> {
        let host = host(app)?;
        MissionScope::require_active(&host.store, &project, &session)?;
        let scope = MissionScope::new(&project, &session, &id)?;
        app.manage(Missions::default());
        let registry = app.state::<Missions>();
        let mut slots = registry.0.lock().map_err(|_| unavailable())?;
        slots.retain(|_, slot| slot.strong_count() != 0);
        let entry = slots
            .entry((project.clone(), session.clone(), scope.id()))
            .or_default();
        let slot = entry.upgrade().unwrap_or_else(|| {
            let slot = Arc::new(Slot::default());
            *entry = Arc::downgrade(&slot);
            slot
        });
        Ok(Self {
            host,
            project,
            session,
            scope,
            slot,
        })
    }

    fn load(&self) -> Result<DurableMission> {
        MissionScope::require_active(&self.host.store, &self.project, &self.session)?;
        DurableMission::load(
            &self.host.store,
            self.scope.clone(),
            &CancellationToken::new(),
        )
    }

    fn active(&self) -> Result<bool> {
        Ok(self.slot.reservation()?.is_some())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MissionInput {
    objective: String,
    bounds: RcBounds,
    target_hz: f64,
    tolerance_hz: f64,
    max_iterations: u32,
    budget_limit: u64,
    time_limit_ms: u64,
    chief_model: String,
    worker_model: String,
    moonshot: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    mission_id: String,
    status: &'static str,
    reason: Option<StopReason>,
    objective: String,
    bounds: RcBounds,
    iterations_completed: u32,
    units_spent: u64,
    budget_limit: u64,
    winner: Option<(RcParameters, Evaluation)>,
}

fn status(mission: &DurableMission, active: bool) -> Result<Status> {
    let engine = mission.engine();
    let (status, reason) = match engine.map(ResearchEngine::status) {
        None => ("draft", None),
        Some(RunStatus::Paused) => ("paused", None),
        Some(RunStatus::Running) if !active => ("suspended", None),
        Some(RunStatus::Stopped(StopReason::Interrupted)) if active && mission.in_flight() => {
            ("running", None)
        }
        Some(RunStatus::Stopped(reason)) => ("stopped", Some(reason)),
        Some(RunStatus::Running) => ("running", None),
    };
    Ok(Status {
        mission_id: mission.scope().id(),
        status,
        reason,
        objective: mission.spec().objective.clone(),
        bounds: engine.map_or(mission.spec().bounds, ResearchEngine::active_bounds),
        iterations_completed: engine.map_or(0, ResearchEngine::iterations_completed),
        units_spent: engine.map_or(0, ResearchEngine::units_spent),
        budget_limit: mission.spec().budget_limit,
        winner: engine
            .map(ResearchEngine::best)
            .transpose()?
            .flatten()
            .map(|w| (w.parameters, w.measurement)),
    })
}

#[tauri::command]
pub(crate) async fn native_mission_create(
    app: AppHandle,
    project_id: String,
    session_id: String,
    input: MissionInput,
) -> Result<Status> {
    let host = host(&app)?;
    MissionScope::require_active(&host.store, &project_id, &session_id)?;
    if input.objective.len() > 4096
        || input.max_iterations > 32
        || input.budget_limit > 256
        || input.time_limit_ms > 86_400_000
        || input.chief_model.len() > 256
        || input.worker_model.len() > 256
    {
        return Err(invalid(
            "Choose a bounded objective, model and mission budget.",
        ));
    }
    let route = host.active_provider()?;
    route.model_capabilities(&input.chief_model).await?;
    if input.worker_model != input.chief_model {
        route.model_capabilities(&input.worker_model).await?;
    }
    let mut spec =
        AutonomousMissionSpec::rc_low_pass(input.target_hz, input.tolerance_hz, input.bounds);
    spec.objective = input.objective;
    spec.max_iterations = input.max_iterations;
    spec.budget_limit = input.budget_limit;
    spec.time_limit_ms = input.time_limit_ms;
    for (role, model) in [
        (ResearchRole::Chief, &input.chief_model),
        (ResearchRole::Worker, &input.worker_model),
        (ResearchRole::Moonshot, &input.worker_model),
    ] {
        if role == ResearchRole::Moonshot && !input.moonshot {
            spec.roles.remove(&role);
        } else {
            spec.roles.insert(
                role,
                RoleBinding {
                    primary: Endpoint {
                        provider: route.binding().into(),
                        model: model.clone(),
                    },
                    fallback: None,
                },
            );
        }
    }
    // The independent verifier remains the frozen native RC evaluator.
    let _edit = host.provider_edit()?;
    host.require_active_provider(&route)?;
    MissionScope::require_active(&host.store, &project_id, &session_id)?;
    status(
        &DurableMission::create(&host.store, &project_id, &session_id, spec)?,
        false,
    )
}

async fn launch(owned: Owned, resume: bool) -> Result<Status> {
    let slot = Arc::clone(&owned.slot);
    let _boundary = slot.boundary.lock().await;
    let mission = owned.load()?;
    if owned.active()? {
        return Err(invalid("This mission is already running."));
    }
    let route = owned.host.active_provider()?;
    if route.binding() != mission.spec().roles[&ResearchRole::Chief].primary.provider {
        return Err(invalid(
            "Select the mission’s original provider before continuing.",
        ));
    }
    let reservation = owned
        .host
        .reserve_for_provider(&route, &owned.session, 1, None)?;
    let cancel = reservation.cancel.clone();
    let run = reservation.run.clone();
    let store = &owned.host.store;
    let mut mission = DurableMission::load(store, owned.scope.clone(), &cancel)?;
    if resume {
        match mission.engine().map(ResearchEngine::status) {
            Some(RunStatus::Paused) => mission.steer(
                store,
                SteeringDirective::Resume {
                    note: "Resumed by operator".into(),
                },
            )?,
            Some(RunStatus::Running) => (), // restart at an already committed boundary
            _ => return Err(invalid("This mission cannot resume.")),
        }
    } else {
        mission.start(store, &cancel)?;
    }
    let view = status(&mission, true)?;
    *slot.reservation()? = Some(reservation);
    tauri::async_runtime::spawn(async move {
        loop {
            let _boundary = owned.slot.boundary.lock().await;
            let Ok(active) = owned
                .slot
                .reservation()
                .map(|r| r.as_ref().is_some_and(|r| r.run == run))
            else {
                break;
            };
            if !active {
                break;
            }
            let store = &owned.host.store;
            let outcome = match DurableMission::load(store, owned.scope.clone(), &cancel) {
                Ok(mut mission) => {
                    mission
                        .advance_configured(store, route.binding(), route.provider())
                        .await
                }
                Err(error) => Err(error),
            };
            if !matches!(outcome, Ok(RunStatus::Running)) {
                if let Ok(mut active) = owned.slot.reservation() {
                    active.take();
                }
                break;
            }
        }
    });
    Ok(view)
}

#[tauri::command]
pub(crate) async fn native_mission_start(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Status> {
    launch(
        Owned::open(&app, project_id, session_id, mission_id)?,
        false,
    )
    .await
}

#[tauri::command]
pub(crate) async fn native_mission_resume(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Status> {
    launch(Owned::open(&app, project_id, session_id, mission_id)?, true).await
}

#[tauri::command]
pub(crate) async fn native_mission_status(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Status> {
    let owned = Owned::open(&app, project_id, session_id, mission_id)?;
    status(&owned.load()?, owned.active()?)
}

#[tauri::command]
pub(crate) async fn native_mission_pause(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Status> {
    let owned = Owned::open(&app, project_id, session_id, mission_id)?;
    let _boundary = owned.slot.boundary.lock().await;
    let mut mission = owned.load()?;
    mission.steer(
        &owned.host.store,
        SteeringDirective::Pause {
            note: "Paused by operator".into(),
        },
    )?;
    owned.slot.reservation()?.take();
    status(&mission, false)
}

#[tauri::command]
pub(crate) async fn native_mission_cancel(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Status> {
    let owned = Owned::open(&app, project_id, session_id, mission_id)?;
    owned.load()?;
    if let Some(active) = owned.slot.reservation()?.as_ref() {
        active.cancel.cancel();
    }
    let _boundary = owned.slot.boundary.lock().await;
    let mut mission = owned.load()?;
    if !mission
        .engine()
        .is_some_and(|e| matches!(e.status(), RunStatus::Stopped(_)))
    {
        mission.cancel(&owned.host.store)?;
    }
    owned.slot.reservation()?.take();
    status(&mission, false)
}

#[tauri::command]
pub(crate) async fn native_mission_steer(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
    bounds: RcBounds,
    note: String,
) -> Result<Status> {
    let owned = Owned::open(&app, project_id, session_id, mission_id)?;
    let _boundary = owned.slot.boundary.lock().await;
    let mut mission = owned.load()?;
    if note.len() > 4096 {
        return Err(invalid("Shorten the steering note."));
    }
    mission.steer(
        &owned.host.store,
        SteeringDirective::NarrowBounds { bounds, note },
    )?;
    status(&mission, owned.active()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CandidateView {
    #[serde(skip)]
    entry: usize,
    role: ResearchRole,
    parameters: RcParameters,
    measurement: Option<Evaluation>,
    verified: Option<bool>,
}

#[derive(Default, Serialize)]
pub(crate) struct Iteration {
    number: u32,
    plan: Option<String>,
    candidates: Vec<CandidateView>,
    steering: Vec<SteeringDirective>,
}

fn iterations(mission: &DurableMission) -> Result<Vec<Iteration>> {
    let Some(engine) = mission.engine() else {
        return Ok(vec![]);
    };
    let entries = engine.blackboard().entries();
    let mut rounds = std::collections::BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let round = rounds.entry(entry.iteration).or_insert_with(|| Iteration {
            number: entry.iteration,
            ..Default::default()
        });
        match &entry.event {
            JournalEvent::Hypothesis { text, .. } => round.plan = Some(text.clone()),
            JournalEvent::Candidate {
                execution,
                parameters,
                ..
            } => {
                let JournalEvent::ExecutionStarted { role, .. } = entries[*execution].event else {
                    return Err(invalid("Invalid candidate origin."));
                };
                round.candidates.push(CandidateView {
                    entry: index,
                    role,
                    parameters: *parameters,
                    measurement: None,
                    verified: None,
                });
            }
            JournalEvent::DeterministicEvaluation {
                candidate,
                measurement,
            } => {
                if let Some(c) = round.candidates.iter_mut().find(|c| c.entry == *candidate) {
                    c.measurement = Some(*measurement);
                }
            }
            JournalEvent::VerifierVerdict {
                evaluation,
                accepted,
                ..
            } => {
                let JournalEvent::DeterministicEvaluation { candidate, .. } =
                    entries[*evaluation].event
                else {
                    return Err(invalid("Invalid evaluation origin."));
                };
                if let Some(c) = round.candidates.iter_mut().find(|c| c.entry == candidate) {
                    c.verified = Some(*accepted);
                }
            }
            JournalEvent::Steering(directive) => round.steering.push(directive.clone()),
            _ => (),
        }
    }
    Ok(rounds.into_values().collect())
}

#[tauri::command]
pub(crate) async fn native_mission_iterations(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Vec<Iteration>> {
    iterations(&Owned::open(&app, project_id, session_id, mission_id)?.load()?)
}

#[derive(Serialize)]
pub(crate) struct Artifact {
    iteration: u32,
    candidate: usize,
    winner: bool,
    edition: Receipt,
}

#[tauri::command]
pub(crate) async fn native_mission_artifacts(
    app: AppHandle,
    project_id: String,
    session_id: String,
    mission_id: String,
) -> Result<Vec<Artifact>> {
    let owned = Owned::open(&app, project_id, session_id, mission_id)?;
    let mission = owned.load()?;
    let winner = mission
        .engine()
        .map(ResearchEngine::best)
        .transpose()?
        .flatten();
    let mut artifacts = Vec::new();
    for round in iterations(&mission)? {
        for (i, candidate) in round
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| c.measurement.is_some())
        {
            artifacts.push(Artifact {
                iteration: round.number,
                candidate: i + 1,
                winner: winner
                    .as_ref()
                    .is_some_and(|w| w.candidate == candidate.entry),
                edition: mission.artifact(&owned.host.store, candidate.entry)?,
            });
        }
    }
    Ok(artifacts)
}
