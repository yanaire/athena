#![forbid(unsafe_code)]
use athena_research::autonomous::{adaptive::AdaptiveWorker, *};
use athena_runtime::CancellationToken;

async fn run(mut spec: AutonomousMissionSpec, adaptive: bool) -> (u32, usize, String) {
    if adaptive {
        spec.roles.get_mut(&ResearchRole::Worker).unwrap().primary = adaptive::endpoint();
    }
    let mut engine = ResearchEngine::new(spec, &CancellationToken::new()).unwrap();
    while engine.status() == RunStatus::Running {
        let mut router = ProviderRouter::default();
        let worker;
        if adaptive {
            worker = AdaptiveWorker::for_round(&engine).unwrap();
            router.register(&worker).unwrap();
        }
        engine.advance(&router).await.unwrap();
    }
    let result = engine.result().unwrap().unwrap();
    assert_eq!(result.reason, StopReason::ToleranceMet);
    assert!(result.winner.unwrap().measurement.absolute_error_hz <= 1e-6);
    let entries = engine.blackboard().entries();
    let mut evaluations = 0;
    let mut reproduced = std::collections::BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        match entry.event {
            JournalEvent::DeterministicEvaluation { .. } => evaluations += 1,
            JournalEvent::VerifierVerdict {
                execution,
                evaluation,
                accepted,
                ..
            } => {
                assert!(accepted && evaluation < execution && execution < index);
                assert!(
                    matches!(&entries[execution].event, JournalEvent::ExecutionStarted {
                    role: ResearchRole::Verifier, endpoint, ..
                } if endpoint == &Endpoint::local_rc())
                );
                let JournalEvent::DeterministicEvaluation {
                    candidate,
                    measurement,
                } = entries[evaluation].event
                else {
                    panic!()
                };
                let JournalEvent::Candidate { parameters, .. } = entries[candidate].event else {
                    panic!()
                };
                assert_eq!(
                    engine.spec().metric.evaluate(parameters).unwrap(),
                    measurement
                );
                assert!(reproduced.insert(evaluation));
            }
            _ => {}
        }
    }
    assert_eq!(evaluations, reproduced.len());
    let restored =
        ResearchEngine::restore(&engine.checkpoint().unwrap(), &CancellationToken::new()).unwrap();
    assert_eq!(restored.result().unwrap().unwrap().sha256, result.sha256);
    (result.iterations_completed, evaluations, result.sha256)
}

#[tokio::test]
async fn ten_cutoffs() {
    let bounds = RcBounds {
        resistance_ohm: Range {
            min: 100.,
            max: 100_000.,
        },
        capacitance_f: Range {
            min: 1e-9,
            max: 1e-6,
        },
    };
    let mut totals = [0; 4];
    for hz in [
        100., 200., 400., 800., 1600., 3200., 6400., 12800., 25600., 50000.,
    ] {
        let spec = AutonomousMissionSpec::rc_low_pass(hz, 1e-6, bounds);
        let base = run(spec.clone(), false).await;
        let fast = run(spec.clone(), true).await;
        assert_eq!(fast, run(spec, true).await);
        println!(
            "{hz} Hz: rounds {} -> {}, evaluations {} -> {}",
            base.0, fast.0, base.1, fast.1
        );
        assert!(fast.0 * 5 <= base.0 * 3 && fast.1 * 5 <= base.1 * 3);
        for (total, n) in totals
            .iter_mut()
            .zip([base.0 as usize, fast.0 as usize, base.1, fast.1])
        {
            *total += n;
        }
    }
    println!(
        "10 targets: rounds {} -> {}, evaluations {} -> {}; all {} adaptive receipts reproduced",
        totals[0], totals[1], totals[2], totals[3], totals[3]
    );
}
