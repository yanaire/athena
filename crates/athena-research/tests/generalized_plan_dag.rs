use athena_core::EngineError;
use athena_research::autonomous::{
    model_routing::{
        ModelPricing, ModelRoutingTable, PhaseModelBinding, ResearchBudget,
        ResearchPhaseRole as Role, ResearchUsage,
    },
    plan::*,
    EvaluationMetric, RcParameters, ResearchDag, TaskStatus,
};
use athena_runtime::CancellationToken;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    time::Duration,
};

fn step(id: &str, tool: &str, kind: ExperimentKind, deps: &[&str]) -> PlanStep {
    PlanStep {
        id: id.into(),
        name: id.into(),
        role: Role::CodeExecution,
        tool_name: tool.into(),
        kind,
        depends_on: deps.iter().map(|s| (*s).into()).collect(),
        parameters: json!({}),
    }
}

fn emg_plan() -> ResearchPlan {
    use ExperimentKind::*;
    ResearchPlan {
        plan_id: "emg".into(),
        version: 1,
        parent_version: None,
        revision_reason: None,
        research_question: "Do spectral features distinguish three gestures across subjects?"
            .into(),
        retrieved_evidence: vec![EvidencePin {
            source_id: "fixture-protocol".into(),
            reference: "Feature fixture design".into(),
            edition_sha256: None,
        }],
        hypothesis: "Adding frequency-domain features improves held-out balanced accuracy.".into(),
        required_datasets: vec![DatasetRequirement {
            dataset_id: "emg-fixture".into(),
            requires_labels: true,
            requires_subject_split: true,
            allow_synthetic: true,
        }],
        required_tools: vec!["extract".into(), "classify".into()],
        experiment_kind: Classification,
        baseline: "RMS nearest centroid".into(),
        evaluation_metrics: vec!["balanced_accuracy".into()],
        seeds: vec![1729, 42],
        verification_criteria: VerificationCriteria {
            min_improvement: Some(0.05),
            max_relative_error: None,
            require_fresh_replay: true,
            require_subject_disjoint: true,
        },
        steps: vec![
            step("compare", "classify", Classification, &["rms", "spectral"]),
            step("rms", "extract", FeatureExtraction, &[]),
            step("spectral", "extract", RmsSpectralAnalysis, &[]),
        ],
        stop_conditions: StopConditions {
            max_failed_experiments: 1,
            stop_on_criteria_met: true,
            stop_on_budget_exhausted: true,
        },
    }
}

fn inventory(tools: &[&str]) -> BTreeSet<String> {
    tools.iter().copied().map(String::from).collect()
}

fn compile(plan: &ResearchPlan) -> Result<ResearchDag<PlanStep>, EngineError> {
    PlanValidator::validate_and_compile(
        plan,
        &inventory(&["extract", "classify"]),
        &CancellationToken::new(),
    )
}

#[test]
fn chief_planning_turn_binds_the_goal_and_checks_the_returned_inventory() {
    let mut plan = emg_plan();
    let evidence = plan.retrieved_evidence.clone();
    let datasets = inventory(&["emg-fixture"]);
    let tools = inventory(&["extract", "classify"]);
    let context = PlanningContext {
        goal: "Compare held-out gesture recognition methods",
        evidence: &evidence,
        dataset_ids: &datasets,
        available_tools: &tools,
    };
    let routes = ModelRoutingTable::local_ollama_default("study-planner");
    let (binding, request) = context.request(&routes, &budget()).unwrap();
    assert_eq!(binding.role, Role::ChiefPlanning);
    assert_eq!(request.model, binding.model_id);
    assert!(request.tools.is_empty());
    let input: serde_json::Value = serde_json::from_str(&request.messages[1].content).unwrap();
    assert_eq!(input["goal"], context.goal);
    assert_eq!(input["available_tools"], json!(tools));
    let accept = |p: &ResearchPlan| {
        context.compile_response(
            &serde_json::to_string(p).unwrap(),
            &CancellationToken::new(),
        )
    };
    let (accepted, dag) = accept(&plan).unwrap();
    assert_eq!(accepted, plan);
    assert_eq!(dag.nodes().len(), 3);
    plan.retrieved_evidence[0].reference = "Invented edition".into();
    assert!(accept(&plan).is_err());
    plan.retrieved_evidence = evidence.clone();
    plan.required_datasets[0].dataset_id = "invented dataset".into();
    assert!(accept(&plan).is_err());
}

#[test]
fn rejects_unknown_tools_edges_cycles_and_incomplete_protocols() {
    let original = emg_plan();
    for (edit, expected) in [
        (
            (|p| p.required_tools.push("unavailable".into())) as fn(&mut ResearchPlan),
            "unavailable_tool",
        ),
        (
            |p| p.steps[0].tool_name = "unavailable".into(),
            "unavailable_tool",
        ),
        (
            |p| p.steps[0].depends_on.push("absent".into()),
            "unknown_dependency",
        ),
        (
            |p| p.steps[1].depends_on.push("compare".into()),
            "dependency_cycle",
        ),
        (|p| p.steps[0].depends_on.push("rms".into()), "invalid_plan"),
        (|p| p.steps[1].id = "compare".into(), "invalid_plan"),
        (|p| p.evaluation_metrics.clear(), "invalid_plan"),
        (|p| p.evaluation_metrics[0] = " ".into(), "invalid_plan"),
        (|p| p.seeds.clear(), "invalid_plan"),
        (|p| p.seeds.push(p.seeds[0]), "invalid_plan"),
        (|p| p.required_datasets.clear(), "invalid_plan"),
        (
            |p| p.retrieved_evidence[0].edition_sha256 = Some("bad".into()),
            "invalid_plan",
        ),
    ] {
        let mut plan = original.clone();
        edit(&mut plan);
        assert_eq!(compile(&plan).err().unwrap().code, expected);
    }
}

#[test]
fn emg_dag_honours_fan_in_and_parent_cancellation() {
    let plan = emg_plan();
    let parent = CancellationToken::new();
    let tools = inventory(&["extract", "classify"]);
    let mut dag = PlanValidator::validate_and_compile(&plan, &tools, &parent).unwrap();
    let ids: Vec<_> = dag.nodes().iter().map(|n| n.task.id.as_str()).collect();
    assert_eq!(ids, ["rms", "spectral", "compare"]);
    assert_eq!(dag.ready(), [0, 1]);
    dag.start(0).unwrap();
    dag.complete(0).unwrap();
    assert!(dag.start(2).is_err());
    dag.start(1).unwrap();
    dag.complete(1).unwrap();
    assert_eq!(dag.ready(), [2]);
    let run = dag.start(2).unwrap();
    parent.cancel();
    assert!(run.is_cancelled());
    assert!(dag.complete(2).is_err());
    assert_eq!(dag.nodes()[2].status, TaskStatus::Cancelled);
    assert_eq!(
        PlanValidator::validate_and_compile(&plan, &tools, &parent)
            .err()
            .unwrap()
            .code,
        "research_cancelled"
    );
}

#[test]
fn rc_plan_executes_seedless_simulation_before_verification() {
    use ExperimentKind::RcCircuitSimulation;
    let mut run = step("simulate", "rc_cutoff", RcCircuitSimulation, &[]);
    run.parameters = json!({"resistance_ohm": 1000.0, "capacitance_f": 0.000001});
    let mut verify = step(
        "verify",
        "relative_error",
        RcCircuitSimulation,
        &["simulate"],
    );
    verify.role = Role::IndependentVerification;
    let plan = ResearchPlan {
        plan_id: "rc".into(),
        research_question: "Is the RC cutoff within 1% of 160 Hz?".into(),
        hypothesis: "The specified circuit meets the tolerance.".into(),
        experiment_kind: RcCircuitSimulation,
        required_datasets: vec![],
        required_tools: vec!["rc_cutoff".into(), "relative_error".into()],
        baseline: "160 Hz design target".into(),
        evaluation_metrics: vec!["relative_error".into()],
        seeds: vec![],
        steps: vec![verify, run],
        verification_criteria: VerificationCriteria {
            min_improvement: None,
            max_relative_error: Some(0.01),
            require_fresh_replay: false,
            require_subject_disjoint: false,
        },
        retrieved_evidence: vec![EvidencePin {
            source_id: "design".into(),
            reference: "First-order low-pass specification".into(),
            edition_sha256: None,
        }],
        ..emg_plan()
    };
    let mut dag = PlanValidator::validate_and_compile(
        &plan,
        &inventory(&["rc_cutoff", "relative_error"]),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(dag.ready(), [0]);
    dag.start(0).unwrap();
    let simulate = &dag.nodes()[0].task;
    assert_eq!(simulate.id, "simulate");
    let result = EvaluationMetric::RcCutoff { target_hz: 160.0 }
        .evaluate(serde_json::from_value::<RcParameters>(simulate.parameters.clone()).unwrap())
        .unwrap();
    dag.complete(0).unwrap();
    assert_eq!(dag.ready(), [1]);
    dag.start(1).unwrap();
    assert_eq!(dag.nodes()[1].task.id, "verify");
    assert!(
        result.absolute_error_hz / 160.0 <= plan.verification_criteria.max_relative_error.unwrap()
    );
    dag.complete(1).unwrap();
    assert!(dag
        .nodes()
        .iter()
        .all(|n| n.status == TaskStatus::Completed));
}

#[test]
fn revisions_preserve_history_and_require_a_new_reason_for_either_frozen_field() {
    let plan = emg_plan();
    let checkpoint = serde_json::to_vec(&plan).unwrap();
    assert_eq!(
        plan.revise(None, |p| p.seeds.push(3)).unwrap_err().code,
        "revision_reason_required"
    );
    let second = plan
        .revise(Some("Add replication seed before execution"), |p| {
            p.seeds.push(3)
        })
        .unwrap();
    assert_eq!((second.version, second.parent_version), (2, Some(1)));
    assert_eq!(second.evaluation_metrics, plan.evaluation_metrics);
    assert_eq!(second.verification_criteria, plan.verification_criteria);
    let mut imported = second.clone();
    imported.revision_reason = None;
    imported.evaluation_metrics = vec!["test_accuracy".into()];
    assert_eq!(
        imported.validate_revision_of(&plan).unwrap_err().code,
        "revision_reason_required"
    );
    imported.revision_reason = Some("Amended before evaluating the test split".into());
    imported.validate_revision_of(&plan).unwrap();
    assert!(imported.validate_revision_of(&second).is_err());
    assert_eq!(
        second
            .revise(None, |p| p.evaluation_metrics.push("accuracy".into()))
            .unwrap_err()
            .code,
        "revision_reason_required"
    );
    let child = second
        .revise(Some("Preregister a tighter replay criterion"), |p| {
            p.verification_criteria.min_improvement = Some(0.1)
        })
        .unwrap();
    assert_eq!((child.version, child.parent_version), (3, Some(2)));
    assert_eq!(
        child.revision_reason.as_deref(),
        Some("Preregister a tighter replay criterion")
    );
    assert_eq!(
        child
            .revise(Some(" "), |p| p
                .verification_criteria
                .require_fresh_replay = false)
            .unwrap_err()
            .code,
        "revision_reason_required"
    );
    assert_eq!(second.verification_criteria.min_improvement, Some(0.05));
    assert_eq!(serde_json::to_vec(&plan).unwrap(), checkpoint);
    assert_eq!(
        serde_json::from_slice::<ResearchPlan>(&checkpoint).unwrap(),
        plan
    );
}

fn budget() -> ResearchBudget {
    ResearchBudget {
        max_tokens: 2_000_000,
        max_wall_clock_seconds: 60,
        max_tool_calls: 4,
        max_experiments: 2,
        ..Default::default()
    }
}

#[test]
fn budgeted_dag_reserves_only_ready_and_affordable_steps() {
    let mut dag = compile(&emg_plan()).unwrap();
    let mut routes = ModelRoutingTable::local_ollama_default("default");
    routes
        .bindings
        .get_mut(&Role::CodeExecution)
        .unwrap()
        .model_id = "experiment-model".into();
    let mut budget = ResearchBudget {
        max_tool_calls: 1,
        ..budget()
    };
    let usage = ResearchUsage {
        tool_calls: 1,
        ..Default::default()
    };
    assert!(dag.start_budgeted(2, &routes, &mut budget, usage).is_err());
    assert!(budget.cost_entries.is_empty());
    let (token, route) = dag.start_budgeted(0, &routes, &mut budget, usage).unwrap();
    assert_eq!(route.model_id, "experiment-model");
    assert_eq!(budget.cost_entries[0].role, Role::CodeExecution);
    assert_eq!(
        dag.start_budgeted(1, &routes, &mut budget, usage)
            .unwrap_err()
            .code,
        "budget_exceeded"
    );
    assert_eq!(dag.nodes()[1].status, TaskStatus::Pending);
    assert_eq!(budget.cost_entries.len(), 1);
    dag.cancel(0).unwrap();
    assert!(token.is_cancelled());
    assert_eq!(budget.tool_calls_used, 1);
}

#[test]
fn local_routes_charge_usage_and_zero_dollars_without_hosted_approval() {
    let table = ModelRoutingTable::local_ollama_default("study-model");
    let mut budget = budget();
    table.validate(&budget).unwrap();
    assert_eq!(table.bindings.len(), 6);
    let binding = &table.bindings[&Role::ChiefPlanning];
    let usage = ResearchUsage {
        input_tokens: 63,
        output_tokens: 37,
        tool_calls: 1,
        experiments: 1,
        elapsed_seconds: 4,
    };
    budget.charge(binding, usage).unwrap();
    assert_eq!(
        (
            budget.tokens_used,
            budget.tool_calls_used,
            budget.experiments_used,
            budget.elapsed_seconds
        ),
        (100, 1, 1, 4)
    );
    assert_eq!(budget.estimated_cost_usd, 0.0);
    assert_eq!(budget.cost_entries.len(), 1);
    let snapshot = serde_json::to_value(&budget).unwrap();
    for usage in [
        ResearchUsage {
            output_tokens: u64::MAX,
            ..Default::default()
        },
        ResearchUsage {
            tool_calls: u32::MAX,
            ..Default::default()
        },
        ResearchUsage {
            experiments: 2,
            ..Default::default()
        },
        ResearchUsage {
            elapsed_seconds: 57,
            ..Default::default()
        },
    ] {
        assert_eq!(
            budget.charge(binding, usage).unwrap_err().code,
            "budget_exceeded"
        );
        assert_eq!(serde_json::to_value(&budget).unwrap(), snapshot);
    }
}

#[test]
fn hosted_routes_fail_closed_for_unknown_price_missing_approval_and_cost_cap() {
    let mut table = ModelRoutingTable::local_ollama_default("study-model");
    let role = Role::ManuscriptWriting;
    let unknown = PhaseModelBinding {
        role,
        provider_id: "openai".into(),
        model_id: "hosted-model".into(),
        pricing: ModelPricing::Unknown,
    };
    let mut budget = budget();
    assert!(ModelRoutingTable::local_ollama_default("test:cloud")
        .validate(&budget)
        .is_err());
    assert!(budget
        .charge(
            &PhaseModelBinding {
                pricing: ModelPricing::LocalZeroCost,
                ..unknown.clone()
            },
            ResearchUsage::default()
        )
        .is_err());
    table.bindings.insert(role, unknown.clone());
    let error = table.validate(&budget).unwrap_err();
    assert_eq!(
        (error.code, error.message.as_str()),
        (
            "unknown_model_cost",
            "Hosted model cost is unknown and cannot be assumed free."
        )
    );
    let charge = |b: &mut ResearchBudget, route: &PhaseModelBinding| {
        b.charge(
            route,
            ResearchUsage {
                input_tokens: 500_000,
                output_tokens: 250_000,
                ..Default::default()
            },
        )
    };
    assert_eq!(
        charge(&mut budget, &unknown).unwrap_err().code,
        "unknown_model_cost"
    );
    let hosted = PhaseModelBinding {
        pricing: ModelPricing::KnownUsdPerMillion {
            input_usd: 1.0,
            output_usd: 2.0,
        },
        ..unknown
    };
    table.bindings.insert(role, hosted.clone());
    budget.max_cost_usd = Some(1.0);
    assert_eq!(
        table.validate(&budget).unwrap_err().code,
        "approval_required"
    );
    assert!(charge(&mut budget, &hosted).is_err());
    budget.hosted_cost_approved = true;
    budget.max_cost_usd = None;
    assert!(table.validate(&budget).is_err());
    assert!(charge(&mut budget, &hosted).is_err());
    budget.max_cost_usd = Some(1.0);
    table.validate(&budget).unwrap();
    charge(&mut budget, &hosted).unwrap();
    assert_eq!(budget.estimated_cost_usd, 1.0);
    assert_eq!(
        charge(&mut budget, &hosted).unwrap_err().code,
        "budget_exceeded"
    );
    assert_eq!(budget.tokens_used, 750_000);
    assert_eq!(budget.cost_entries.len(), 1);
    for rate in [f64::NAN, f64::INFINITY, -0.1] {
        let invalid = PhaseModelBinding {
            pricing: ModelPricing::KnownUsdPerMillion {
                input_usd: rate,
                output_usd: 0.0,
            },
            ..hosted.clone()
        };
        assert!(charge(&mut budget, &invalid).is_err());
    }
    table.bindings.remove(&role);
    assert!(table.validate(&budget).is_err());
}

fn feature_fixture() -> String {
    // Class-independent RMS plus two gesture-dependent features; subjects never cross folds.
    let mut csv = "row_id,subject_id,label,split,rms,mean_frequency,waveform_length\n".to_owned();
    for (subject, split) in [
        (1, "train"),
        (2, "train"),
        (3, "train"),
        (4, "val"),
        (5, "test"),
        (6, "test"),
    ] {
        for (label, freq, length) in [("open", 40, 10), ("close", 90, 20), ("rest", 30, 55)] {
            writeln!(
                csv,
                "{subject}-{label},s{subject},{label},{split},1,{freq},{length}"
            )
            .unwrap();
        }
    }
    csv
}

#[tokio::test]
#[cfg_attr(not(unix), ignore = "The native notebook kernel requires POSIX")]
async fn real_kernel_compares_four_models_and_records_subject_leakage_as_a_failed_attempt() {
    let csv = feature_fixture();
    let token = CancellationToken::new();
    let timeout = Duration::from_secs(60);
    let records = run_python_tabular_classification(&csv, &[1729, 42], &token, timeout)
        .await
        .unwrap();
    assert_eq!(records.len(), 2);
    let mut ledger = ExperimentLedger::default();
    for (record, seed) in records.into_iter().zip([1729, 42]) {
        assert_eq!(record.seed, seed);
        assert!(
            matches!(record.status, RunOutcome::Succeeded),
            "{:?}",
            record.status
        );
        assert!(record.python_version.starts_with("3."));
        assert_eq!(record.code_sha256.len(), 64);
        assert!(record.code_sha256.bytes().all(|c| c.is_ascii_hexdigit()));
        let predictions = record.predictions_csv.as_ref().unwrap();
        let mut lines = predictions.lines();
        assert_eq!(
            lines.next().unwrap(),
            "row_id,subject_id,split,model,actual,predicted"
        );
        let mut counts = BTreeMap::new();
        let mut tested = BTreeSet::new();
        for line in lines {
            let cols: Vec<_> = line.split(',').collect();
            assert_eq!(cols.len(), 6);
            assert!(tested.insert((cols[0], cols[3])));
            assert_eq!(cols[0], format!("{}-{}", &cols[1][1..], cols[4]));
            match cols[1] {
                "s4" => assert!(matches!(cols[2], "val" | "validation")),
                "s5" | "s6" => {
                    assert_eq!(cols[2], "test");
                    let (n, correct) = counts.entry(cols[3]).or_insert((0, 0));
                    *n += 1;
                    *correct += usize::from(cols[4] == cols[5]);
                }
                s => panic!("unexpected held-out subject {s}"),
            }
        }
        assert_eq!(tested.len(), 9 * 4);
        for model in [
            "baseline",
            "standardized_knn",
            "ridge_linear",
            "multifeature_centroid",
        ] {
            let (count, correct) = counts[model];
            let scores = &record.metrics["models"][model]["test"];
            let expected = if model == "baseline" { 1.0 / 3.0 } else { 1.0 };
            assert_eq!(count, 6);
            assert_eq!(
                scores["accuracy"].as_f64().unwrap(),
                correct as f64 / count as f64
            );
            assert!((scores["balanced_accuracy"].as_f64().unwrap() - expected).abs() < 1e-12);
            let matrix = scores["confusion_matrix"].as_array().unwrap();
            assert_eq!(matrix.len(), 3);
            for row in matrix {
                assert_eq!(
                    row.as_array()
                        .unwrap()
                        .iter()
                        .map(|n| n.as_u64().unwrap())
                        .sum::<u64>(),
                    2
                );
            }
            assert!(
                (scores["macro_f1"].as_f64().unwrap()
                    - if model == "baseline" { 1.0 / 6.0 } else { 1.0 })
                .abs()
                    < 1e-12
            );
        }
        println!(
            "kernel={} seed={} code_sha256={} models={}",
            record.python_version, seed, record.code_sha256, record.metrics["models"]
        );
        ledger.record(record.clone()).unwrap();
        assert!(ledger.record(record).is_err());
    }
    let overlapping = csv.replace(",s5,", ",s1,");
    run_python_tabular_classification_for_step(
        &overlapping,
        &[1729],
        4,
        "compare",
        &mut ledger,
        &token,
        timeout,
    )
    .await
    .unwrap();
    assert_eq!(ledger.entries().len(), 3);
    let failed = &ledger.entries()[2];
    assert!(matches!(&failed.status, RunOutcome::Failed {code, ..} if !code.is_empty()));
    assert_eq!(
        (failed.plan_version, failed.step_id.as_str()),
        (4, "compare")
    );
    assert!(failed.predictions_csv.is_none());
    assert!(matches!(ledger.entries()[0].status, RunOutcome::Succeeded));
    let stored = serde_json::to_vec(&ledger).unwrap();
    assert_eq!(
        serde_json::from_slice::<ExperimentLedger>(&stored).unwrap(),
        ledger
    );
}

#[tokio::test]
#[cfg_attr(not(unix), ignore = "The native notebook kernel requires POSIX")]
async fn channel_feature_export_can_run_with_two_subjects_and_no_validation_fold() {
    let csv = "subject_id,split,label,ch2_mav,ch2_rms,ch2_wl,ch2_zc\n\
        a,train,grip,3,4,6,1\na,train,rest,1,2,4,0\nb,test,grip,3,4,6,1\nb,test,rest,1,2,4,0\n";
    let plan = emg_plan()
        .revise(
            Some("Use single high-entropy seed for two-subject test"),
            |p| {
                p.seeds = vec![u64::MAX];
                p.required_tools = vec!["classify".into()];
                p.steps = vec![step(
                    "compare-windows",
                    "classify",
                    ExperimentKind::Classification,
                    &[],
                )];
            },
        )
        .unwrap();
    let routes = ModelRoutingTable::local_ollama_default("experiment-model");
    let mut budget = budget();
    let mut dag = compile(&plan).unwrap();
    let (token, binding) = dag
        .start_budgeted(
            0,
            &routes,
            &mut budget,
            ResearchUsage {
                experiments: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(binding.role, Role::CodeExecution);
    let mut ledger = ExperimentLedger::default();
    run_python_tabular_classification_for_step(
        csv,
        &plan.seeds,
        plan.version,
        &dag.nodes()[0].task.id,
        &mut ledger,
        &token,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    let record = &ledger.entries()[0];
    assert_eq!(
        (record.plan_version, record.step_id.as_str()),
        (2, "compare-windows")
    );
    assert_eq!((budget.tool_calls_used, budget.experiments_used), (1, 1));
    assert!(
        matches!(record.status, RunOutcome::Succeeded),
        "{:?}",
        record.status
    );
    assert_eq!(record.metrics["baseline_feature"], "ch2_rms");
    assert_eq!(
        record.metrics["models"]["baseline"]["test"]["accuracy"],
        1.0
    );
    assert!(record.metrics["models"]["baseline"]["validation"].is_null());
    assert_eq!(
        record.predictions_csv.as_ref().unwrap().lines().count(),
        1 + 2 * 4
    );
    dag.complete(0).unwrap();
    assert_eq!(dag.nodes()[0].status, TaskStatus::Completed);
}

#[tokio::test]
#[cfg_attr(not(unix), ignore = "The native notebook kernel requires POSIX")]
async fn cancelling_an_admitted_batch_records_the_attempt_and_skips_later_seeds() {
    let mut csv = String::from("subject_id,split,label,rms,waveform_length\n");
    for i in 0..6000 {
        let (id, split) = if i < 3000 {
            ("s1", "train")
        } else {
            ("s2", "test")
        };
        writeln!(csv, "{id},{split},{},1,{}", i % 3, i % 5).unwrap();
    }
    let token = CancellationToken::new();
    let mut ledger = ExperimentLedger::default();
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        token.cancel();
    };
    let (_, result) = tokio::join!(
        cancel,
        run_python_tabular_classification_for_step(
            &csv,
            &[1, 2, 3],
            1,
            "in-flight",
            &mut ledger,
            &token,
            Duration::from_secs(30)
        )
    );
    assert_eq!(result.unwrap_err().code, "research_cancelled");
    assert_eq!(ledger.entries().len(), 1);
    assert!(
        matches!(&ledger.entries()[0].status, RunOutcome::Failed {code, ..} if code == "research_cancelled")
    );
}

#[tokio::test]
async fn pre_cancelled_and_expired_classification_stop_before_execution() {
    let token = CancellationToken::new();
    let err = run_python_tabular_classification(&feature_fixture(), &[1], &token, Duration::ZERO)
        .await
        .unwrap_err();
    assert_eq!(err.code, "research_timeout");
    token.cancel();
    let err =
        run_python_tabular_classification(&feature_fixture(), &[1], &token, Duration::from_secs(1))
            .await
            .unwrap_err();
    assert_eq!(err.code, "research_cancelled");
}
