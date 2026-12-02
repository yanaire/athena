//! Desktop mission boundaries, routed model calls and real ideal-RC tool receipts.
use async_trait::async_trait;
use athena_core::{EngineError, ModelDelta, ModelRequest, Provider, TurnEnd};
use athena_research::autonomous::*;
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Mutex};
use tokio::sync::Notify;

const PROJECT: &str = "lab";
const SESSION: &str = "filter-design";
const BINDING: &str = "selected-provider-profile";

fn workspace() -> (tempfile::TempDir, PathBuf, DesktopStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/lab.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project(PROJECT, "Circuits").unwrap();
    store
        .create_session(PROJECT, SESSION, "Filter design")
        .unwrap();
    (dir, path, store)
}

fn spec() -> AutonomousMissionSpec {
    let mut spec = AutonomousMissionSpec::rc_low_pass(
        1000.0,
        1e-6,
        RcBounds {
            resistance_ohm: Range {
                min: 1000.0,
                max: 5000.0,
            },
            capacitance_f: Range {
                min: 10e-9,
                max: 100e-9,
            },
        },
    );
    for (role, model) in [
        (ResearchRole::Chief, "planner"),
        (ResearchRole::Worker, "designer"),
        (ResearchRole::Moonshot, "designer"),
    ] {
        spec.roles.get_mut(&role).unwrap().primary = Endpoint {
            provider: BINDING.into(),
            model: model.into(),
        };
    }
    spec
}

#[derive(Default)]
struct LabProvider {
    calls: Mutex<Vec<(u64, String)>>,
    block_chief: bool,
    entered: Notify,
}

#[async_trait]
impl Provider for LabProvider {
    fn id(&self) -> &str {
        "adapter-family"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        assert!(request.tools.is_empty());
        assert_eq!(request.messages.len(), 2);
        let wire: Value = serde_json::from_str(&request.messages[1].content).unwrap();
        let planning = request.model == "planner";
        let assignment = &wire[if planning { "Chief" } else { "Propose" }];
        let role = if planning {
            "Chief"
        } else {
            assignment["role"].as_str().unwrap()
        };
        let iteration = assignment["iteration"].as_u64().unwrap();
        self.calls
            .lock()
            .unwrap()
            .push((iteration, role.to_owned()));
        if planning && self.block_chief {
            self.entered.notify_one();
            std::future::pending::<()>().await;
        }
        let plan = format!("Check the RC product in iteration {iteration}.");
        let incumbent = &assignment["incumbent"];
        let best_r = if iteration == 1 {
            assert!(incumbent.is_null());
            2000.0
        } else {
            assert_eq!(incumbent[0]["resistance_ohm"], 2000.0);
            assert_eq!(assignment["bounds"]["resistance_ohm"]["max"], 2200.0);
            let measured = incumbent[1]["cutoff_hz"].as_f64().unwrap();
            assert!((measured - 795.774715).abs() < 1e-6);
            2000.0 * measured / 1000.0
        };
        let part = |r: f64| json!({"resistance_ohm":r, "capacitance_f":100e-9});
        let reply = if planning {
            json!({"Hypothesis":plan})
        } else {
            assert_eq!(request.model, "designer");
            assert_eq!(assignment["hypothesis"], plan);
            let candidates = match role {
                "Worker" => vec![
                    part(best_r),
                    part(if iteration == 1 { 3000.0 } else { 1700.0 }),
                ],
                "Moonshot" => vec![part(if iteration == 1 { 4000.0 } else { 2100.0 })],
                _ => panic!("unexpected proposal role {role}"),
            };
            json!({"Proposals":{"candidates": candidates, "self_assessment":"All candidates have zero error."}})
        };
        emit(ModelDelta::Text(reply.to_string()))?;
        Ok(TurnEnd {
            tool_calls: vec![],
            usage: Default::default(),
        })
    }
}

fn router(provider: &LabProvider) -> ProviderRouter<'_> {
    let mut router = ProviderRouter::default();
    router.register_as(BINDING, provider).unwrap();
    router
}

#[cfg(unix)]
#[tokio::test]
async fn routed_rounds_use_sweep_receipts_and_resume_from_disk() {
    let (_dir, path, store) = workspace();
    let cancel = CancellationToken::new();
    let provider = LabProvider::default();
    let routes = router(&provider);
    let mut mission = DurableMission::create(&store, PROJECT, SESSION, spec()).unwrap();
    let scope = mission.scope().clone();
    mission.start(&store, &cancel).unwrap();
    assert_eq!(
        mission.advance(&store, &routes).await.unwrap(),
        RunStatus::Running
    );
    let first = mission.engine().unwrap().best().unwrap().unwrap();
    assert!((first.measurement.absolute_error_hz - 204.225285).abs() < 1e-6);
    mission
        .steer(
            &store,
            SteeringDirective::Pause {
                note: "Check stock".into(),
            },
        )
        .unwrap();
    let bounds = RcBounds {
        resistance_ohm: Range {
            min: 1400.,
            max: 2200.,
        },
        ..spec().bounds
    };
    mission
        .steer(
            &store,
            SteeringDirective::NarrowBounds {
                bounds,
                note: "Use stocked resistors".into(),
            },
        )
        .unwrap();
    let prefix = mission.engine().unwrap().blackboard().head().to_owned();
    drop(mission);
    drop(store);

    let store = DesktopStore::open_existing(&path).unwrap();
    let mut mission = DurableMission::load(&store, scope.clone(), &cancel).unwrap();
    assert_eq!(
        mission.advance(&store, &routes).await.unwrap(),
        RunStatus::Paused
    );
    assert_eq!(mission.engine().unwrap().active_bounds(), bounds);
    assert_eq!(mission.engine().unwrap().blackboard().head(), prefix);
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    mission
        .steer(
            &store,
            SteeringDirective::Resume {
                note: "Continue".into(),
            },
        )
        .unwrap();
    assert_eq!(
        mission.advance(&store, &routes).await.unwrap(),
        RunStatus::Stopped(StopReason::ToleranceMet)
    );

    let loaded = DurableMission::load(&store, scope, &cancel).unwrap();
    let engine = loaded.engine().unwrap();
    let result = engine.result().unwrap().unwrap();
    assert_eq!((result.iterations_completed, result.units_spent), (2, 12));
    let winner = result.winner.unwrap();
    assert!(winner.measurement.absolute_error_hz <= 1e-6);
    assert_eq!(
        result.sha256,
        mission.engine().unwrap().result().unwrap().unwrap().sha256
    );
    let entries = engine.blackboard().entries();
    let mut sweeps = 0;
    for entry in entries {
        let JournalEvent::VerifierVerdict {
            execution,
            evaluation,
            accepted,
            ..
        } = entry.event
        else {
            continue;
        };
        assert!(accepted);
        assert!(
            matches!(&entries[execution].event, JournalEvent::ExecutionStarted { role: ResearchRole::Verifier, endpoint, .. } if *endpoint == Endpoint::local_rc())
        );
        let JournalEvent::DeterministicEvaluation {
            candidate,
            measurement,
        } = entries[evaluation].event
        else {
            panic!("missing measurement")
        };
        let receipt = loaded.artifact(&store, candidate).unwrap();
        let (_, bytes) = store
            .publication(PROJECT, &receipt.name, receipt.version)
            .unwrap();
        let artifact: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(artifact["candidate_sha256"], entries[candidate].sha256);
        assert_eq!(artifact["execution"]["tool_id"], "ideal-rc-response");
        assert_eq!(artifact["execution"]["exit_code"], 0);
        assert_eq!(artifact["execution"]["streams_complete"], true);
        let trace = artifact["trace_csv"].as_str().unwrap();
        assert_eq!(
            artifact["execution"]["stdout_sha256"],
            format!("{:x}", Sha256::digest(trace))
        );
        assert_eq!(trace.lines().count(), 18);
        let (frequency, gain) = trace.lines().nth(9).unwrap().split_once(',').unwrap();
        assert!((gain.parse::<f64>().unwrap() - 0.5).abs() <= 1e-12);
        assert_eq!(frequency.parse::<f64>().unwrap(), measurement.cutoff_hz);
        assert_eq!(
            measurement.absolute_error_hz,
            (measurement.cutoff_hz - 1000.0).abs()
        );
        sweeps += 1;
    }
    assert_eq!(sweeps, 6);
    let calls = provider.calls.lock().unwrap();
    for iteration in [1, 2] {
        let roles: Vec<_> = calls
            .iter()
            .filter(|(n, _)| *n == iteration)
            .map(|(_, role)| role.as_str())
            .collect();
        assert_eq!(roles, ["Chief", "Worker", "Moonshot"]);
    }
}

#[tokio::test]
async fn cancelled_live_call_persists_and_cannot_replay() {
    let (_dir, path, store) = workspace();
    let cancel = CancellationToken::new();
    let mut mission = DurableMission::create(&store, PROJECT, SESSION, spec()).unwrap();
    mission.start(&store, &cancel).unwrap();
    let scope = mission.scope().clone();
    let provider = LabProvider {
        block_chief: true,
        ..Default::default()
    };
    let routes = router(&provider);
    let observe = async {
        provider.entered.notified().await;
        let snapshot =
            DurableMission::load(&store, scope.clone(), &CancellationToken::new()).unwrap();
        assert!(snapshot.in_flight());
        assert_eq!(
            snapshot.engine().unwrap().status(),
            RunStatus::Stopped(StopReason::Interrupted)
        );
        cancel.cancel();
    };
    let (status, ()) = tokio::join!(mission.advance(&store, &routes), observe);
    assert_eq!(status.unwrap(), RunStatus::Stopped(StopReason::Cancelled));
    drop(mission);
    drop(store);
    let store = DesktopStore::open_existing(&path).unwrap();
    let mut saved = DurableMission::load(&store, scope, &CancellationToken::new()).unwrap();
    assert!(!saved.in_flight());
    assert_eq!(
        saved.advance(&store, &routes).await.unwrap(),
        RunStatus::Stopped(StopReason::Cancelled)
    );
    let engine = saved.engine().unwrap();
    assert_eq!(
        (engine.iterations_completed(), engine.units_spent()),
        (0, 1)
    );
    assert!(engine.best().unwrap().is_none());
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
}

#[test]
fn stale_draft_and_other_conversation_cannot_modify_the_checkpoint() {
    let (_dir, _path, store) = workspace();
    let cancel = CancellationToken::new();
    let mut draft = DurableMission::create(&store, PROJECT, SESSION, spec()).unwrap();
    let scope = draft.scope().clone();
    let mut stale = DurableMission::load(&store, scope.clone(), &cancel).unwrap();
    draft.cancel(&store).unwrap();
    assert_eq!(
        stale.start(&store, &cancel).unwrap_err().code,
        "mission_changed"
    );
    store
        .create_session(PROJECT, "other", "Other conversation")
        .unwrap();
    assert!(MissionScope::require_active(&store, PROJECT, SESSION).is_err());
    let wrong = MissionScope::new(PROJECT, "other", &scope.id()).unwrap();
    assert!(
        matches!(DurableMission::load(&store, wrong, &cancel), Err(error) if error.code == "mission_not_found")
    );
    let saved = DurableMission::load(&store, scope, &cancel).unwrap();
    assert_eq!(
        saved.engine().unwrap().status(),
        RunStatus::Stopped(StopReason::Cancelled)
    );
}
