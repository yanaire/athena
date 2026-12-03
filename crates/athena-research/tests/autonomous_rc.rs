use async_trait::async_trait;
use athena_core::{
    EngineError, ModelDelta, ModelRequest, Provider, ProviderRunState, TurnEnd, Usage,
};
use athena_research::autonomous::*;
use athena_runtime::CancellationToken;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::{sync::Notify, time::Duration};

fn spec() -> AutonomousMissionSpec {
    AutonomousMissionSpec::rc_low_pass(
        1000.0,
        1e-6,
        RcBounds {
            resistance_ohm: Range {
                min: 1000.0,
                max: 10_000.0,
            },
            capacitance_f: Range {
                min: 10e-9,
                max: 100e-9,
            },
        },
    )
}

fn engine(spec: AutonomousMissionSpec) -> ResearchEngine {
    ResearchEngine::new(spec, &CancellationToken::new()).unwrap()
}

fn sha(value: &impl Serialize) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(value).unwrap()))
}

#[tokio::test]
async fn rc_search_improves_and_every_winning_receipt_reproduces() {
    let router = ProviderRouter::default();
    let mut run = engine(spec());
    assert!(run.result().unwrap().is_none());
    assert_eq!(run.advance(&router).await.unwrap(), RunStatus::Running);
    let baseline = run.best().unwrap().unwrap();
    assert!(baseline.measurement.absolute_error_hz > 1.0);
    assert_eq!(
        run.run(&router).await.unwrap(),
        RunStatus::Stopped(StopReason::ToleranceMet)
    );
    let result = run.result().unwrap().unwrap();
    assert_eq!((result.iterations_completed, result.units_spent), (2, 12));
    let board = run.blackboard().entries();
    let mut previous = sha(run.spec());
    assert_eq!(result.spec_sha256, previous);
    let mut measured = [0; 2];
    let mut moonshots = [0; 2];
    for (id, entry) in board.iter().enumerate() {
        assert_eq!(
            entry.sha256,
            sha(&(&previous, entry.iteration, &entry.event))
        );
        previous = entry.sha256.clone();
        let round = (entry.iteration - 1) as usize;
        match &entry.event {
            JournalEvent::Candidate {
                execution,
                hypothesis,
                parameters,
            } => {
                assert!(*execution < id && *hypothesis < *execution);
                assert!(matches!(
                    board[*hypothesis].event,
                    JournalEvent::Hypothesis { .. }
                ));
                assert!(run.active_bounds().contains(*parameters));
                if matches!(
                    board[*execution].event,
                    JournalEvent::ExecutionStarted {
                        role: ResearchRole::Moonshot,
                        ..
                    }
                ) {
                    moonshots[round] += 1;
                }
            }
            JournalEvent::DeterministicEvaluation {
                candidate,
                measurement,
            } => {
                assert!(*candidate < id);
                let JournalEvent::Candidate { parameters, .. } = board[*candidate].event else {
                    panic!("missing proposal");
                };
                let expected = 1.0
                    / (2.0
                        * std::f64::consts::PI
                        * parameters.resistance_ohm
                        * parameters.capacitance_f);
                assert!((measurement.cutoff_hz - expected).abs() < 1e-10);
                assert!((measurement.absolute_error_hz - (expected - 1000.0).abs()).abs() < 1e-10);
                measured[round] += 1;
            }
            _ => {}
        }
    }
    assert_eq!((measured, moonshots), ([3, 3], [1, 1]));
    assert_eq!(result.journal_sha256, previous);
    let winner = result.winner.as_ref().unwrap();
    assert!(winner.measurement.absolute_error_hz <= 1e-6);
    assert!(
        matches!(board[winner.verdict].event, JournalEvent::VerifierVerdict { evaluation, accepted: true, .. } if evaluation == winner.evaluation)
    );
    assert!(
        matches!(board[winner.evaluation].event, JournalEvent::DeterministicEvaluation { candidate, measurement } if candidate == winner.candidate && measurement == winner.measurement)
    );
    assert_eq!(
        result.sha256,
        sha(&(
            &result.spec_sha256,
            &result.journal_sha256,
            &result.winner,
            result.reason,
            result.iterations_completed,
            result.units_spent
        ))
    );
    // Re-entering a finished run is idempotent.
    run.advance(&router).await.unwrap();
    assert_eq!(run.result().unwrap().unwrap().sha256, result.sha256);
}

#[tokio::test]
async fn pause_restore_and_steering_preserve_history_and_change_eligible_winner() {
    let router = ProviderRouter::default();
    let mut run = engine(spec());
    run.advance(&router).await.unwrap();
    run.steer(SteeringDirective::Pause {
        note: "Check available parts".into(),
    })
    .unwrap();
    let narrowed = RcBounds {
        resistance_ohm: Range {
            min: 1200.0,
            max: 1800.0,
        },
        ..run.active_bounds()
    };
    run.steer(SteeringDirective::NarrowBounds {
        bounds: narrowed,
        note: "Use the stocked resistors".into(),
    })
    .unwrap();
    assert!(run.best().unwrap().is_none());
    let head = run.blackboard().head().to_owned();
    assert!(run
        .steer(SteeringDirective::NarrowBounds {
            bounds: spec().bounds,
            note: "Widen".into()
        })
        .is_err());
    assert_eq!(head, run.blackboard().head());
    let snapshot = run.checkpoint().unwrap();
    let mut restored = ResearchEngine::restore(&snapshot, &CancellationToken::new()).unwrap();
    assert_eq!(snapshot, restored.checkpoint().unwrap());
    assert_eq!(restored.run(&router).await.unwrap(), RunStatus::Paused);
    assert_eq!(
        (restored.iterations_completed(), restored.units_spent()),
        (1, 6)
    );
    let prefix = restored.blackboard().entries().len();
    for fork in [&mut run, &mut restored] {
        fork.steer(SteeringDirective::Resume {
            note: "Continue with stocked parts".into(),
        })
        .unwrap();
        assert_eq!(
            fork.run(&router).await.unwrap(),
            RunStatus::Stopped(StopReason::ToleranceMet)
        );
        assert_eq!(fork.blackboard().entries()[prefix - 1].sha256, head);
        assert_eq!(fork.spec().bounds, spec().bounds);
        assert_eq!(fork.active_bounds(), narrowed);
        for entry in &fork.blackboard().entries()[prefix..] {
            if let JournalEvent::Candidate { parameters, .. } = entry.event {
                assert!(entry.iteration > 1 && narrowed.contains(parameters));
            }
        }
        assert!(narrowed.contains(fork.best().unwrap().unwrap().parameters));
    }
    assert_eq!(
        run.result().unwrap().unwrap().sha256,
        restored.result().unwrap().unwrap().sha256
    );
    let terminal =
        ResearchEngine::restore(&restored.checkpoint().unwrap(), &CancellationToken::new())
            .unwrap();
    assert_eq!(
        terminal.result().unwrap().unwrap().sha256,
        run.result().unwrap().unwrap().sha256
    );
}

#[tokio::test]
async fn limits_are_enforced_before_dispatch_and_partial_rounds_keep_verified_evidence() {
    let router = ProviderRouter::default();
    for (limit, spent, completed, winner) in [
        (1, 1, 0, false),
        (3, 3, 0, false),
        (4, 4, 0, true),
        (6, 6, 1, true),
        (7, 7, 1, true),
    ] {
        let mut spec = spec();
        spec.budget_limit = limit;
        let mut run = engine(spec);
        assert_eq!(
            run.run(&router).await.unwrap(),
            RunStatus::Stopped(StopReason::BudgetLimit)
        );
        assert_eq!(
            (
                run.units_spent(),
                run.iterations_completed(),
                run.best().unwrap().is_some()
            ),
            (spent, completed, winner)
        );
    }
    let mut spec = spec();
    spec.max_iterations = 1;
    let mut run = engine(spec);
    assert_eq!(
        run.run(&router).await.unwrap(),
        RunStatus::Stopped(StopReason::IterationLimit)
    );
    assert_eq!(run.iterations_completed(), 1);
    assert!(
        run.best().unwrap().unwrap().measurement.absolute_error_hz
            > run.spec().stopping.absolute_tolerance_hz
    );
}

#[test]
fn schema_rejects_invalid_or_unexecutable_specs() {
    for mutate in [
        (|s: &mut AutonomousMissionSpec| s.max_iterations = 0) as fn(&mut AutonomousMissionSpec),
        |s| s.time_limit_ms = 0,
        |s| s.budget_limit = 0,
        |s| s.objective.clear(),
        |s| s.stopping.absolute_tolerance_hz = f64::NAN,
        |s| s.bounds.resistance_ohm.min = 0.,
        |s| s.bounds.capacitance_f.min = 1.,
        |s| s.bounds.capacitance_f.max = f64::MAX,
        |s| {
            s.metric = EvaluationMetric::RcCutoff {
                target_hz: f64::INFINITY,
            }
        },
        |s| s.allowed_tools.clear(),
        |s| {
            s.roles.remove(&ResearchRole::Chief);
        },
        |s| {
            s.roles
                .get_mut(&ResearchRole::Worker)
                .unwrap()
                .primary
                .model
                .clear()
        },
    ] {
        let mut spec = spec();
        mutate(&mut spec);
        assert!(ResearchEngine::new(spec, &CancellationToken::new()).is_err());
    }
}

#[tokio::test]
async fn checkpoint_rejects_mutated_metric_journal_and_counters() {
    let mut run = engine(spec());
    run.advance(&ProviderRouter::default()).await.unwrap();
    let bytes = run.checkpoint().unwrap();
    for (path, value, recompute_envelope) in [
        ("/state/spec/metric/RcCutoff/target_hz", json!(800), true),
        ("/state/board/entries/0/iteration", json!(12), true),
        ("/state/units_spent", json!(0), false),
        ("/version", json!(100), false),
    ] {
        let mut saved: Value = serde_json::from_slice(&bytes).unwrap();
        *saved.pointer_mut(path).unwrap() = value;
        // Preserve declaration order for a genuine envelope digest below by replacing
        // bytes directly in the original typed serialization.
        let mut encoded = serde_json::to_vec(&saved).unwrap();
        if recompute_envelope {
            let original = std::str::from_utf8(&bytes).unwrap();
            let old_hash = saved["sha256"].as_str().unwrap();
            let altered = if path.contains("target_hz") {
                original.replacen("\"target_hz\":1000.0", "\"target_hz\":800.0", 1)
            } else {
                original.replacen("\"iteration\":1", "\"iteration\":12", 1)
            };
            assert_ne!(original, altered);
            let state_json = altered
                .split_once("\"state\":")
                .unwrap()
                .1
                .strip_suffix('}')
                .unwrap();
            let new_hash = format!("{:x}", Sha256::digest(state_json.as_bytes()));
            encoded = altered.replacen(old_hash, &new_hash, 1).into_bytes();
        }
        assert!(ResearchEngine::restore(&encoded, &CancellationToken::new()).is_err());
    }
}

#[test]
fn dag_enforces_topology_and_cancels_only_dependent_branches() {
    let parent = CancellationToken::new();
    let mut dag = ResearchDag::new(&parent);
    assert!(dag.add("cycle", &[0]).is_err());
    let a = dag.add("a", &[]).unwrap();
    let b = dag.add("b", &[]).unwrap();
    let c = dag.add("c", &[a]).unwrap();
    let join = dag.add("join", &[b, c]).unwrap();
    assert_eq!(dag.ready(), vec![a, b]);
    assert!(dag.start(c).is_err());
    let a_token = dag.start(a).unwrap();
    dag.start(b).unwrap();
    dag.complete(b).unwrap();
    dag.cancel(a).unwrap();
    assert!(a_token.is_cancelled() && !parent.is_cancelled());
    for id in [a, c, join] {
        assert_eq!(dag.nodes()[id].status, TaskStatus::Cancelled);
    }
    assert_eq!(dag.nodes()[b].status, TaskStatus::Completed);
    assert!(dag.ready().is_empty() && dag.complete(a).is_err());
    let late = dag.add("late", &[join]).unwrap();
    assert_eq!(dag.nodes()[late].status, TaskStatus::Cancelled);
    let independent = dag.add("independent", &[b]).unwrap();
    let token = dag.start(independent).unwrap();
    parent.cancel();
    assert!(token.is_cancelled());
    dag.refresh();
    assert_eq!(dag.nodes()[independent].status, TaskStatus::Cancelled);
}

fn remote(provider: &str, model: &str) -> Endpoint {
    Endpoint {
        provider: provider.into(),
        model: model.into(),
    }
}

struct Scripted {
    id: &'static str,
    calls: AtomicUsize,
    worker_r: f64,
}

#[async_trait]
impl Provider for Scripted {
    fn id(&self) -> &str {
        self.id
    }
    async fn stream(
        &self,
        _: &ModelRequest,
        _: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        panic!("expected isolated run state");
    }
    async fn stream_in_run(
        &self,
        request: &ModelRequest,
        state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let used = state.state::<bool>()?;
        assert!(!*used);
        *used = true;
        assert_eq!(request.messages.len(), 2);
        assert!(request.tools.is_empty());
        let assignment: Value = serde_json::from_str(&request.messages[1].content).unwrap();
        let reply = match request.model.as_str() {
            "planner" => {
                assert!(assignment.get("Chief").is_some());
                json!({"Hypothesis":"Try opposite ends of the resistance interval."})
            }
            "worker" => {
                assert_eq!(assignment["Propose"]["role"], "Worker");
                assert!(assignment["Propose"]["hypothesis"]
                    .as_str()
                    .unwrap()
                    .contains("opposite ends"));
                json!({"Proposals":{"candidates":[{"resistance_ohm": self.worker_r, "capacitance_f":10e-9},
                    {"resistance_ohm":4000., "capacitance_f":20e-9}], "self_assessment":"I claim zero error for both candidates."}})
            }
            "reviewer" => {
                assert!(assignment.get("Verify").is_some());
                assert!(!request.messages[1].content.contains("claim zero error"));
                let r = assignment["Verify"]["parameters"]["resistance_ohm"]
                    .as_f64()
                    .unwrap();
                json!({"Verdict":{"accepted": r == 4000., "note":"Independent review completed."}})
            }
            _ => panic!("unexpected routed model"),
        };
        emit(ModelDelta::Text(reply.to_string()))?;
        Ok(TurnEnd {
            tool_calls: vec![],
            usage: Usage {
                input_tokens: Some(2),
                output_tokens: Some(3),
            },
        })
    }
}

#[tokio::test]
async fn provider_fallback_and_verifier_isolation_do_not_promote_self_assessments() {
    let mut spec = spec();
    spec.max_iterations = 1;
    spec.roles.insert(
        ResearchRole::Chief,
        RoleBinding {
            primary: remote("primary", "planner"),
            fallback: None,
        },
    );
    spec.roles.insert(
        ResearchRole::Worker,
        RoleBinding {
            primary: remote("absent", "worker"),
            fallback: Some(remote("primary", "worker")),
        },
    );
    spec.roles.insert(
        ResearchRole::Verifier,
        RoleBinding {
            primary: remote("secondary", "reviewer"),
            fallback: None,
        },
    );
    let primary = Scripted {
        id: "primary",
        calls: AtomicUsize::new(0),
        worker_r: 1000.,
    };
    let secondary = Scripted {
        id: "secondary",
        calls: AtomicUsize::new(0),
        worker_r: 1000.,
    };
    // The existing workflow token budget can additionally span multiple role calls.
    let bounded = athena_research::budget::WorkflowLimits::new(60, 256)
        .unwrap()
        .bind(&primary);
    let mut router = ProviderRouter::default();
    router.register(&bounded).unwrap();
    router.register(&secondary).unwrap();
    assert!(router.register(&secondary).is_err());
    let mut run = engine(spec);
    assert_eq!(
        run.run(&router).await.unwrap(),
        RunStatus::Stopped(StopReason::IterationLimit)
    );
    assert_eq!(primary.calls.load(Ordering::SeqCst), 2);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 3);
    assert_eq!(run.units_spent(), 7);
    let board = run.blackboard().entries();
    assert!(board.iter().any(|e| matches!(&e.event, JournalEvent::UnverifiedSelfAssessment { text, .. } if text.contains("claim zero error"))));
    let (failed, failed_entry) = board.iter().enumerate().find(|(_,e)| matches!(&e.event, JournalEvent::ExecutionFailed { error_code, .. } if error_code == "provider_unavailable")).unwrap();
    let JournalEvent::ExecutionFailed { execution, .. } = failed_entry.event else {
        unreachable!()
    };
    let JournalEvent::ExecutionStarted {
        endpoint,
        assignment_sha256,
        ..
    } = &board[execution].event
    else {
        panic!("missing failed attempt");
    };
    assert_eq!(endpoint.provider, "absent");
    assert!(
        matches!(&board[failed+1].event, JournalEvent::ExecutionStarted { endpoint, assignment_sha256: retry, .. } if endpoint.provider == "primary" && retry == assignment_sha256)
    );
    let winner = run.best().unwrap().unwrap();
    assert_eq!(winner.parameters.resistance_ohm, 4000.);
    assert!(winner.measurement.absolute_error_hz > 900.);
    assert_eq!(
        board
            .iter()
            .filter(|e| matches!(
                e.event,
                JournalEvent::VerifierVerdict {
                    accepted: false,
                    ..
                }
            ))
            .count(),
        2
    );
}

#[tokio::test]
async fn invalid_proposal_stops_without_partial_batch_or_fallback() {
    let mut spec = spec();
    spec.roles.insert(
        ResearchRole::Chief,
        RoleBinding {
            primary: remote("script", "planner"),
            fallback: None,
        },
    );
    spec.roles.insert(
        ResearchRole::Worker,
        RoleBinding {
            primary: remote("script", "worker"),
            fallback: Some(Endpoint::local_rc()),
        },
    );
    let provider = Scripted {
        id: "script",
        calls: AtomicUsize::new(0),
        worker_r: 1.,
    };
    let mut router = ProviderRouter::default();
    router.register(&provider).unwrap();
    let mut run = engine(spec);
    assert_eq!(
        run.advance(&router).await.unwrap_err().code,
        "invalid_research"
    );
    assert_eq!(run.status(), RunStatus::Stopped(StopReason::Failed));
    assert_eq!(run.units_spent(), 2);
    assert!(!run
        .blackboard()
        .entries()
        .iter()
        .any(|e| matches!(e.event, JournalEvent::Candidate { .. })));
}

struct WaitingProvider(Notify);
#[async_trait]
impl Provider for WaitingProvider {
    fn id(&self) -> &str {
        "waiting"
    }
    async fn stream(
        &self,
        _: &ModelRequest,
        _: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.0.notify_one();
        std::future::pending().await
    }
}

fn waiting_spec() -> AutonomousMissionSpec {
    let mut spec = spec();
    spec.roles.insert(
        ResearchRole::Chief,
        RoleBinding {
            primary: remote("waiting", "planner"),
            fallback: Some(Endpoint::local_rc()),
        },
    );
    spec
}

#[tokio::test]
async fn cancellation_interrupts_active_dispatch_and_suppresses_descendants_and_fallback() {
    let provider = WaitingProvider(Notify::new());
    let mut router = ProviderRouter::default();
    router.register(&provider).unwrap();
    let parent = CancellationToken::new();
    let mut run = ResearchEngine::new(waiting_spec(), &parent).unwrap();
    let (status, ()) = tokio::join!(run.run(&router), async {
        provider.0.notified().await;
        parent.cancel();
    });
    assert_eq!(status.unwrap(), RunStatus::Stopped(StopReason::Cancelled));
    assert_eq!(run.units_spent(), 1);
    assert_eq!(run.blackboard().entries().len(), 2);
    assert!(
        matches!(&run.blackboard().entries()[1].event, JournalEvent::ExecutionFailed { error_code, .. } if error_code == "research_cancelled")
    );
    let restored =
        ResearchEngine::restore(&run.checkpoint().unwrap(), &CancellationToken::new()).unwrap();
    assert_eq!(restored.status(), run.status());
}

#[tokio::test]
async fn deadline_interrupts_inference_and_survives_a_paused_checkpoint() {
    let provider = WaitingProvider(Notify::new());
    let mut router = ProviderRouter::default();
    router.register(&provider).unwrap();
    let mut spec = waiting_spec();
    spec.time_limit_ms = 50;
    let mut paused = engine(spec.clone());
    paused
        .steer(SteeringDirective::Pause {
            note: "Waiting for review".into(),
        })
        .unwrap();
    let snapshot = paused.checkpoint().unwrap();
    let mut run = engine(spec);
    assert_eq!(
        run.run(&router).await.unwrap(),
        RunStatus::Stopped(StopReason::TimeLimit)
    );
    assert_eq!(run.units_spent(), 1);
    tokio::time::sleep(Duration::from_millis(5)).await;
    let mut restored = ResearchEngine::restore(&snapshot, &CancellationToken::new()).unwrap();
    assert_eq!(restored.status(), RunStatus::Stopped(StopReason::TimeLimit));
    assert!(restored
        .steer(SteeringDirective::Resume {
            note: "Resume".into()
        })
        .is_err());
    assert_eq!(restored.units_spent(), 0);
}

#[tokio::test]
async fn dropping_an_advance_future_cannot_replay_an_unsettled_charge() {
    let provider = WaitingProvider(Notify::new());
    let mut router = ProviderRouter::default();
    router.register(&provider).unwrap();
    let mut run = engine(waiting_spec());
    tokio::select! {
        _ = provider.0.notified() => {},
        _ = run.advance(&router) => panic!("provider should still be pending"),
    }
    assert_eq!(run.status(), RunStatus::Stopped(StopReason::Interrupted));
    let mut restored =
        ResearchEngine::restore(&run.checkpoint().unwrap(), &CancellationToken::new()).unwrap();
    assert_eq!(restored.advance(&router).await.unwrap(), run.status());
    assert_eq!(restored.units_spent(), 1);
}
