use athena_research::autonomous::{
    dataset::SubjectSplit,
    plan::{run_python_tabular_classification, ExperimentRunRecord, RunOutcome},
    verification::{
        aggregate_seed_outcomes, mcnemar_paired_comparison, recount_multiclass_metrics,
        verify_artifact_editions, verify_input_digest, verify_python_classification_replay,
        verify_rc_simulation, verify_subject_split_leakage, ClassifiedRow, SeedOutcome,
        SeedSchedule, SeedStatus,
    },
};
use athena_runtime::CancellationToken;
use athena_storage::{publication::Receipt, DesktopStore};
use athena_tooling::engineering_rc::{simulate_rc_filter, RcAnalysisInput};
use sha2::{Digest, Sha256};
use std::time::Duration;

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-12,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn verifies_pinned_input_and_exact_publication_editions() {
    const RAW: &[u8] = b"abc";
    const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(verify_input_digest(RAW, SHA).unwrap().actual_sha256, SHA);
    assert!(verify_input_digest(b"ABC", SHA).is_err());
    assert!(verify_input_digest(RAW, &SHA[..63]).is_err());
    assert!(verify_input_digest(RAW, &"z".repeat(64)).is_err());

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let database = root.join("verification/native.db");
    let store = DesktopStore::open(&database, None).unwrap();
    let project = "verification";
    store
        .create_project(project, "Independent verification")
        .unwrap();
    let first: Receipt = store
        .publish(project, "evidence.csv", "text/csv", None, RAW)
        .unwrap();
    const MARKER: &[u8] = b"unique raw payload for the second publication edition";
    let second = store
        .publish(project, "evidence.csv", "text/csv", None, MARKER)
        .unwrap();

    let report =
        verify_artifact_editions(&store, project, &[first.clone(), second.clone()]).unwrap();
    assert!(report.verified);
    assert_eq!(report.artifacts.len(), 2);
    assert!(report.artifacts.iter().all(|item| item.verified));

    for tampered in [
        Receipt {
            sha256: second.sha256.clone(),
            ..first.clone()
        },
        Receipt {
            size: first.size + 1,
            ..first.clone()
        },
        Receipt {
            version: second.version + 1,
            ..first.clone()
        },
        Receipt {
            media_type: "application/json".into(),
            ..first.clone()
        },
    ] {
        let report =
            verify_artifact_editions(&store, project, &[second.clone(), tampered]).unwrap();
        assert!(!report.verified);
        assert!(report.artifacts[0].verified);
        assert!(!report.artifacts[1].verified);
    }

    drop(store);
    let mut on_disk = std::fs::read(&database).unwrap();
    let matches: Vec<_> = on_disk
        .windows(MARKER.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == MARKER).then_some(index))
        .collect();
    let [index] = matches.as_slice() else {
        panic!("expected exactly one copy of the test payload in the database");
    };
    on_disk[*index] ^= 1;
    std::fs::write(&database, on_disk).unwrap();
    let store = DesktopStore::open_existing(&database).unwrap();
    let report = verify_artifact_editions(&store, project, &[first, second]).unwrap();
    assert!(!report.verified);
    assert!(report.artifacts[0].verified);
    assert!(!report.artifacts[1].verified);
    assert_eq!(
        report.artifacts[1].error_code.as_deref(),
        Some("integrity_error")
    );
}

fn row(subject_id: &str, actual: &str, baseline: &str, proposed: &str) -> ClassifiedRow {
    ClassifiedRow {
        subject_id: subject_id.into(),
        actual: actual.into(),
        baseline_predicted: baseline.into(),
        proposed_predicted: proposed.into(),
    }
}

#[test]
fn rejects_training_and_out_of_split_subjects_in_held_out_predictions() {
    let split = SubjectSplit {
        seed: 17,
        train_subjects: vec!["train-a".into()],
        validation_subjects: vec!["validation-a".into()],
        test_subjects: vec!["test-a".into(), "test-b".into()],
    };
    let mut rows = vec![
        row("test-a", "grip", "rest", "grip"),
        row("test-a", "rest", "rest", "rest"),
        row("test-b", "pinch", "pinch", "pinch"),
    ];
    assert_eq!(
        verify_subject_split_leakage(&split, &rows)
            .unwrap()
            .prediction_rows,
        3
    );
    for subject in ["train-a", "validation-a", "unlisted"] {
        rows[0].subject_id = subject.into();
        assert!(
            verify_subject_split_leakage(&split, &rows).is_err(),
            "{subject}"
        );
    }
    rows[0].subject_id = "test-a".into();
    let overlapping = SubjectSplit {
        train_subjects: vec!["test-a".into()],
        ..split
    };
    assert!(verify_subject_split_leakage(&overlapping, &rows).is_err());
}

#[test]
fn recounts_imbalanced_synthetic_multiclass_metrics_from_rows() {
    let actual = ["grip", "grip", "grip", "pinch", "pinch", "rest"].map(str::to_owned);
    let predicted = ["grip", "grip", "pinch", "pinch", "rest", "pinch"].map(str::to_owned);
    let report = recount_multiclass_metrics(&actual, &predicted).unwrap();
    assert_eq!(report.total_samples, 6);
    for (actual, counts) in [
        ("grip", [2, 1, 0]),
        ("pinch", [0, 1, 1]),
        ("rest", [0, 1, 0]),
    ] {
        let observed =
            ["grip", "pinch", "rest"].map(|label| report.confusion_matrix[actual][label]);
        assert_eq!(observed, counts);
    }
    close(report.accuracy, 0.5);
    close(report.balanced_accuracy, 7.0 / 18.0);
    close(report.macro_f1, 0.4);
    for (label, support, precision, recall, f1) in [
        ("grip", 3, 1.0, 2.0 / 3.0, 0.8),
        ("pinch", 2, 1.0 / 3.0, 0.5, 0.4),
        ("rest", 1, 0.0, 0.0, 0.0),
    ] {
        let class = &report.per_class[label];
        assert_eq!(class.support, support);
        close(class.precision, precision);
        close(class.recall, recall);
        close(class.f1, f1);
    }
    assert!(recount_multiclass_metrics(&actual, &predicted[..5]).is_err());
    assert!(recount_multiclass_metrics(&[], &[]).is_err());

    let actual = ["A", "A"].map(str::to_owned);
    let predicted = ["A", "B"].map(str::to_owned);
    let report = recount_multiclass_metrics(&actual, &predicted).unwrap();
    close(report.balanced_accuracy, 0.5);
    close(report.macro_f1, 1.0 / 3.0);
    assert_eq!(report.per_class["B"].support, 0);

    let distinct_labels = (0..3000)
        .map(|index| format!("c{index}"))
        .collect::<Vec<_>>();
    assert_eq!(
        recount_multiclass_metrics(&distinct_labels, &distinct_labels)
            .unwrap_err()
            .code,
        "confusion_matrix_too_large"
    );
}

#[test]
fn mcnemar_recounts_discordances_and_exact_binomial_tail() {
    let baseline_only = row("s1", "grip", "grip", "rest");
    let proposed_only = row("s1", "pinch", "rest", "pinch");
    let concordant = [
        row("s2", "rest", "rest", "rest"),
        row("s2", "rest", "grip", "pinch"),
    ];

    let tied = mcnemar_paired_comparison(&concordant).unwrap();
    assert_eq!((tied.b, tied.c), (0, 0));
    close(tied.chi_squared, 0.0);
    close(tied.exact_p_value, 1.0);

    let mut rows = [
        vec![baseline_only.clone(); 3],
        vec![proposed_only.clone(); 10],
    ]
    .concat();
    rows.extend_from_slice(&concordant);
    let result = mcnemar_paired_comparison(&rows).unwrap();
    assert_eq!((result.b, result.c), (3, 10));
    close(result.chi_squared, 36.0 / 13.0);
    close(
        result.exact_p_value,
        2.0 * (1.0 + 13.0 + 78.0 + 286.0) / 8192.0,
    );

    let rows = [vec![baseline_only; 990], vec![proposed_only; 1010]].concat();
    let large = mcnemar_paired_comparison(&rows).unwrap();
    assert_eq!((large.b, large.c), (990, 1010));
    close(large.chi_squared, 361.0 / 2000.0);
    close(large.exact_p_value, 0.670_954_485_555_654_5);
}

fn schedule(seeds: Vec<u64>) -> SeedSchedule {
    SeedSchedule {
        seeds,
        preregistered_metric: "balanced_accuracy".into(),
        minimum_improvement: 0.2,
    }
}

fn verified(seed: u64, baseline: f64, proposed: f64, supported: bool) -> SeedOutcome {
    SeedOutcome {
        seed,
        status: SeedStatus::Verified,
        baseline_score: Some(baseline),
        proposed_score: Some(proposed),
        improvement: Some(proposed - baseline),
        reproduced: true,
        supported,
    }
}

fn failed(seed: u64, status: SeedStatus) -> SeedOutcome {
    SeedOutcome {
        seed,
        status,
        baseline_score: None,
        proposed_score: None,
        improvement: None,
        reproduced: false,
        supported: false,
    }
}

#[test]
fn aggregates_preregistered_seeds_and_preserves_failures_and_subthreshold_results() {
    for invalid in [schedule(vec![]), schedule(vec![7, 7])] {
        assert_eq!(
            aggregate_seed_outcomes(&invalid, vec![]).unwrap_err().code,
            "invalid_seed_schedule"
        );
    }
    let schedule = schedule(vec![23, 7, 11, 3]);
    let outcome_failed = failed(
        7,
        SeedStatus::Failed {
            code: "kernel_failure".into(),
            message: "Kernel exited".into(),
        },
    );
    let outcomes = vec![
        verified(23, 0.5, 0.75, true),
        outcome_failed,
        failed(11, SeedStatus::ReplayMismatch),
        verified(3, 0.625, 0.75, false),
    ];
    let report = aggregate_seed_outcomes(&schedule, outcomes.clone()).unwrap();
    assert_eq!(
        (
            report.total_seeds,
            report.completed_seeds,
            report.failed_seeds,
            report.reproduced_seeds,
            report.supported_seeds
        ),
        (4, 2, 2, 2, 1)
    );
    assert_eq!(report.outcomes, outcomes);
    close(report.mean_baseline.unwrap(), 0.5625);
    close(report.mean_proposed.unwrap(), 0.75);
    close(report.mean_improvement.unwrap(), 0.1875);
    close(report.std_baseline.unwrap(), 0.125 / 2.0_f64.sqrt());
    close(report.std_proposed.unwrap(), 0.0);
    close(report.std_improvement.unwrap(), 0.125 / 2.0_f64.sqrt());
    close(report.min_improvement.unwrap(), 0.125);
    close(report.max_improvement.unwrap(), 0.25);

    let missing = outcomes[..3].to_vec();
    let mut duplicate = outcomes.clone();
    duplicate[3].seed = 7;
    let mut unexpected = outcomes.clone();
    unexpected[3].seed = 100;
    for incomplete in [missing, duplicate, unexpected] {
        assert_eq!(
            aggregate_seed_outcomes(&schedule, incomplete)
                .unwrap_err()
                .code,
            "incomplete_seed_schedule"
        );
    }
    let mut inconsistent = outcomes;
    inconsistent[3].supported = true;
    assert!(aggregate_seed_outcomes(&schedule, inconsistent).is_err());
}

#[test]
fn zero_improvement_cannot_support_a_positive_threshold_smaller_than_epsilon() {
    let schedule = SeedSchedule {
        minimum_improvement: f64::EPSILON / 2.0,
        ..schedule(vec![7])
    };
    let report = aggregate_seed_outcomes(&schedule, vec![verified(7, 0.5, 0.5, false)]).unwrap();
    assert_eq!((report.reproduced_seeds, report.supported_seeds), (1, 0));
    assert_eq!(report.mean_improvement, Some(0.0));
    assert!(aggregate_seed_outcomes(&schedule, vec![verified(7, 0.5, 0.5, true)]).is_err());
}

// Rows of sklearn.datasets.load_iris (see athena-tooling's plugins/python/iris.py).
// The 1-based source row numbers serve as specimen keys in the runner's subject_id column.
const IRIS_FEATURES: &str = r#"subject_id,split,label,sepal_length_cm,sepal_width_cm,petal_length_cm,petal_width_cm,row_id
iris-001,train,setosa,5.1,3.5,1.4,0.2,1
iris-010,train,setosa,4.9,3.1,1.5,0.1,10
iris-025,train,setosa,4.8,3.4,1.9,0.2,25
iris-040,validation,setosa,5.1,3.4,1.5,0.2,40
iris-049,test,setosa,5.3,3.7,1.5,0.2,49
iris-051,train,versicolor,7.0,3.2,4.7,1.4,51
iris-060,train,versicolor,5.2,2.7,3.9,1.4,60
iris-075,train,versicolor,6.4,2.9,4.3,1.3,75
iris-090,validation,versicolor,5.5,2.5,4.0,1.3,90
iris-099,test,versicolor,5.1,2.5,3.0,1.1,99
iris-101,train,virginica,6.3,3.3,6.0,2.5,101
iris-110,train,virginica,7.2,3.6,6.1,2.5,110
iris-125,train,virginica,6.7,3.3,5.7,2.1,125
iris-140,validation,virginica,6.9,3.1,5.4,2.1,140
iris-150,test,virginica,5.9,3.0,5.1,1.8,"specimen, ""150"""
"#;

#[tokio::test]
#[cfg_attr(not(unix), ignore = "requires the Unix Python notebook adapter")]
async fn local_python_replays_saved_classification_and_detects_tampered_evidence() {
    let cancel = CancellationToken::new();
    let timeout = Duration::from_secs(30);
    let plan = schedule(vec![7, 17]);
    let saved = run_python_tabular_classification(IRIS_FEATURES, &plan.seeds, &cancel, timeout)
        .await
        .unwrap();
    assert_eq!(saved.len(), 2);
    for record in &saved {
        assert_eq!(record.status, RunOutcome::Succeeded);
        assert!(!record.python_version.is_empty());
    }
    let saved = serde_json::from_slice::<Vec<_>>(&serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_replay_interruption(&plan, &saved).await;
    let missing =
        verify_python_classification_replay(IRIS_FEATURES, &plan, &saved[..1], &cancel, timeout)
            .await
            .unwrap_err();
    assert_eq!(missing.code, "incomplete_seed_schedule");
    let report =
        verify_python_classification_replay(IRIS_FEATURES, &plan, &saved, &cancel, timeout)
            .await
            .unwrap();
    assert_eq!((report.reproduced_seeds, report.supported_seeds), (2, 2));
    close(report.mean_baseline.unwrap(), 1.0 / 3.0);
    close(report.mean_proposed.unwrap(), 2.0 / 3.0);
    close(report.mean_improvement.unwrap(), 1.0 / 3.0);
    println!(
        "Python {} Iris fixture replay for {:?}: baseline={:.6}, proposed={:.6}, improvement={:.6}",
        saved[0].python_version,
        plan.seeds,
        report.mean_baseline.unwrap(),
        report.mean_proposed.unwrap(),
        report.mean_improvement.unwrap()
    );

    let mut single = schedule(vec![7]);
    single.preregistered_metric = "standardized_knn.macro_f1".into();
    let qualified =
        verify_python_classification_replay(IRIS_FEATURES, &single, &saved[..1], &cancel, timeout)
            .await
            .unwrap();
    assert_eq!(qualified.reproduced_seeds, 1);
    close(qualified.mean_baseline.unwrap(), 2.0 / 9.0);
    close(qualified.mean_proposed.unwrap(), 5.0 / 9.0);
    assert!(qualified.std_improvement.is_none());

    let mut rows = saved[0].clone();
    let predictions = rows.predictions_csv.as_mut().unwrap();
    assert!(predictions.contains(r#""specimen, ""150""",iris-150,test,"#));
    let original = "test,baseline,virginica,versicolor";
    assert!(predictions.contains(original));
    *predictions = predictions.replacen(original, "test,baseline,virginica,virginica", 1);
    let mut input_hash = saved[0].clone();
    input_hash.metrics["input_sha256"] =
        serde_json::json!(format!("{:x}", Sha256::digest(b"drift")));
    let mut code_hash = saved[0].clone();
    code_hash.code_sha256 = "0".repeat(64);
    let mut metrics = saved[0].clone();
    metrics.metrics["models"]["standardized_knn"]["test"]["macro_f1"] = serde_json::json!(0.75);
    for tampered in [rows, input_hash, code_hash, metrics] {
        let report = verify_python_classification_replay(
            IRIS_FEATURES,
            &single,
            &[tampered],
            &cancel,
            timeout,
        )
        .await
        .unwrap();
        assert_eq!(report.failed_seeds, 1);
        assert_eq!(report.outcomes[0].status, SeedStatus::ReplayMismatch);
        assert!(!report.outcomes[0].reproduced);
        assert!(report.mean_improvement.is_none());
    }

    let mut historical_failure = saved[1].clone();
    let code = "classification_python_error".to_owned();
    let message = "The historical kernel stopped.".to_owned();
    historical_failure.status = RunOutcome::Failed {
        code: code.clone(),
        message: message.clone(),
    };
    historical_failure.metrics = serde_json::Value::Null;
    historical_failure.predictions_csv = None;
    let failure = failed(17, SeedStatus::Failed { code, message });
    let single = schedule(vec![17]);
    let report = verify_python_classification_replay(
        IRIS_FEATURES,
        &single,
        std::slice::from_ref(&historical_failure),
        &cancel,
        timeout,
    )
    .await
    .unwrap();
    assert_eq!(report.outcomes, vec![failure.clone()]);
    assert_eq!(report.replay_attempts[&17], RunOutcome::Succeeded);
    assert_eq!((report.completed_seeds, report.failed_seeds), (0, 1));
    assert!(report.mean_baseline.is_none());
    assert!(report.mean_proposed.is_none());
    assert!(report.mean_improvement.is_none());
    assert!(report.std_improvement.is_none());
    assert!(report.min_improvement.is_none());
    assert!(report.max_improvement.is_none());

    let mixed_schedule = SeedSchedule {
        minimum_improvement: 0.5,
        ..plan
    };
    let mixed = verify_python_classification_replay(
        IRIS_FEATURES,
        &mixed_schedule,
        &[saved[0].clone(), historical_failure],
        &cancel,
        timeout,
    )
    .await
    .unwrap();
    assert_eq!(
        (
            mixed.completed_seeds,
            mixed.failed_seeds,
            mixed.reproduced_seeds,
            mixed.supported_seeds
        ),
        (1, 1, 1, 0)
    );
    assert_eq!(mixed.outcomes[0].status, SeedStatus::Verified);
    assert!(!mixed.outcomes[0].supported);
    assert_eq!(mixed.outcomes[1], failure);
    close(mixed.mean_improvement.unwrap(), 1.0 / 3.0);
}

async fn assert_replay_interruption(plan: &SeedSchedule, saved: &[ExperimentRunRecord]) {
    let timeout = Duration::from_secs(30);
    let cancel = CancellationToken::new();
    let pre_cancelled = CancellationToken::new();
    pre_cancelled.cancel();
    for (token, duration, code) in [
        (&pre_cancelled, timeout, "research_cancelled"),
        (&cancel, Duration::ZERO, "research_timeout"),
    ] {
        let error =
            verify_python_classification_replay(IRIS_FEATURES, plan, saved, token, duration)
                .await
                .unwrap_err();
        assert_eq!(error.code, code);
    }

    let replay = verify_python_classification_replay(IRIS_FEATURES, plan, saved, &cancel, timeout);
    tokio::pin!(replay);
    tokio::select! {
        biased;
        result = &mut replay => panic!("replay finished before cancellation: {result:?}"),
        _ = std::future::ready(()) => cancel.cancel(),
    }
    let report = replay.await.unwrap();
    assert_eq!(report.replay_attempts.len(), 1);
    assert!(matches!(&report.replay_attempts[&plan.seeds[0]],
        RunOutcome::Failed { code, .. } if code == "research_cancelled"));
    assert_eq!(report.completed_seeds, 0);
    assert_eq!(report.failed_seeds, plan.seeds.len());
    assert!(report.mean_improvement.is_none());
    assert!(report
        .outcomes
        .iter()
        .map(|outcome| outcome.seed)
        .eq(plan.seeds.iter().copied()));
    for outcome in &report.outcomes {
        assert!(
            matches!(&outcome.status, SeedStatus::Failed { code, .. } if code == "research_cancelled")
        );
    }
}

#[tokio::test]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux")),
    ignore = "requires the macOS or Linux ngspice adapter"
)]
async fn local_ngspice_rc_trace_matches_independent_transfer_and_step_equations() {
    if !athena_tooling::engineering_rc::ngspice_available() {
        eprintln!("Skipping live ngspice check: ngspice is not installed on this host.");
        return;
    }
    let mut simulation =
        simulate_rc_filter(RcAnalysisInput::default(), true, CancellationToken::new())
            .await
            .unwrap();
    let tolerance = 0.005;
    let report = verify_rc_simulation(&simulation, tolerance).unwrap();
    println!("ngspice 1 kΩ, 1 μF, 1 V independent verification: {report:?}");
    assert!(report.verified);
    assert!(report.program_sha256_valid);
    assert!(report.netlist_sha256_valid);
    assert!(report.netlist_digest_matches);
    close(report.theoretical_cutoff_hz, 500.0 / std::f64::consts::PI);
    close(report.theoretical_tau_s, 0.001);
    close(report.theoretical_rise_time_s, 9.0_f64.ln() * 0.001);
    for error in [
        report.cutoff_relative_error,
        report.tau_relative_error,
        report.rise_time_relative_error,
        report.max_bode_gain_relative_error,
        report.max_phase_relative_error,
        report.max_transient_voltage_relative_error,
    ] {
        assert!(error < tolerance, "ngspice relative error: {error}");
    }

    let program_sha256 = std::mem::replace(&mut simulation.program_sha256, "malformed".into());
    let invalid_program = verify_rc_simulation(&simulation, tolerance).unwrap();
    assert!(!invalid_program.verified);
    assert!(!invalid_program.program_sha256_valid);
    simulation.program_sha256 = program_sha256;

    let netlist_len = simulation.netlist.len();
    simulation.netlist.push_str("\n* changed after simulation");
    let invalid_netlist = verify_rc_simulation(&simulation, tolerance).unwrap();
    assert!(!invalid_netlist.verified);
    assert!(invalid_netlist.netlist_sha256_valid);
    assert!(!invalid_netlist.netlist_digest_matches);
    simulation.netlist.truncate(netlist_len);

    let middle_ac = simulation.ac_samples.len() / 2;
    let gain = simulation.ac_samples[middle_ac].gain_v_per_v;
    simulation.ac_samples[middle_ac].gain_v_per_v = 0.9 * gain;
    assert!(
        !verify_rc_simulation(&simulation, tolerance)
            .unwrap()
            .verified
    );
    simulation.ac_samples[middle_ac].gain_v_per_v = gain;
    let middle_transient = simulation.transient_samples.len() / 2;
    simulation.transient_samples[middle_transient].v_out_v *= 0.9;
    assert!(
        !verify_rc_simulation(&simulation, tolerance)
            .unwrap()
            .verified
    );
}
