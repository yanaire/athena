//! End-to-end acceptance scenarios for Athena v0.6.0 Generalized Autonomous Research Engine.
//!
//! - Scenario A: Real public labeled EMG dataset (UCI ML Repository Dataset 481, "EMG data for
//!   gestures", CC BY 4.0, 8 human subjects, 8 sEMG channels, 4 hand gestures) with deferred tool
//!   discovery, immutable edition pinning, subject-disjoint split, dynamic ResearchPlan + DAG,
//!   real Python multi-model classification, independent fresh-kernel verification, persisted
//!   research events with restart replay, and a sealed `project.athena` research bundle.
//! - Scenario B: Engineering RC low-pass filter investigation via dynamically discovered
//!   `ngspice_rc_analysis` tool (AC cutoff + transient step response), explicit approval broker,
//!   independent analytical physics verification, persisted research events with restart replay,
//!   and a sealed `project.athena` research bundle.

use athena_core::{
    research_events::{
        infer_surface_for_media_type, ArtifactEditionRef, ResearchEventKind, SurfaceConnection,
        SurfaceTarget,
    },
    surface::VerificationState,
    v040::{ArtifactRef, ProvenanceRef, ReproductionManifest},
};
use athena_research::autonomous::{
    dataset::{
        parse_and_preprocess_emg_csv, register_emg_dataset_edition, split_by_subject, DataOrigin,
        EmgPreprocessConfig, MissingPolicy,
    },
    events::{replay_research_events, ResearchEventEmitter},
    model_routing::{ModelRoutingTable, ResearchBudget, ResearchPhaseRole as Role},
    plan::{
        run_python_tabular_classification, DatasetRequirement, EvidencePin, ExperimentKind,
        ExperimentLedger, PlanStep, PlanValidator, ResearchPlan, StopConditions,
        VerificationCriteria,
    },
    tool_discovery::{registered_tools, ResearchToolCatalog, ToolCategory, ToolSearchQuery},
    verification::{
        mcnemar_paired_comparison, verify_artifact_editions, verify_python_classification_replay,
        verify_rc_simulation, verify_subject_split_leakage, ClassifiedRow, SeedSchedule,
    },
    TaskStatus,
};
use athena_runtime::{
    chat_tools::{
        approval::{ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision},
        dispatch::{execute_in_run_observed, Invocation},
        ngspice, Access, Capabilities,
    },
    CancellationToken,
};
use athena_storage::{
    publication::Receipt,
    research_bundle::{
        preview_bundle, BundleEntry, BundleManifest, BundleSnapshot, DatasetInclusionPolicy,
        EntryKind, ProvenanceEdge,
    },
    DesktopStore, ScientificBlobStore, StoreQuota,
};
use athena_tooling::engineering_rc::RcFilterSimulation;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

const UCI_EMG_BYTES: &[u8] = include_bytes!("fixtures/uci_emg_gestures_8subjects.csv");
const UCI_EMG_SHA256: &str = "9a87cc28da609c294f787a0663353cadeb5bb13aee60eeed237099bc5412a8c6";
const UCI_EMG_SOURCE_URL: &str = "https://archive.ics.uci.edu/dataset/481/emg+data+for+gestures";

struct RecordingApproval {
    approved: bool,
    requests: Mutex<Vec<String>>,
}

impl RecordingApproval {
    fn allow() -> Arc<Self> {
        Arc::new(Self {
            approved: true,
            requests: Mutex::new(Vec::new()),
        })
    }
}

impl ApprovalBroker for RecordingApproval {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        self.requests.lock().unwrap().push(request.tool.clone());
        let decision = if self.approved {
            Decision::Approve
        } else {
            Decision::Deny
        };
        Box::pin(async move { Ok(decision) })
    }
}

fn artifact_ref(receipt: &Receipt, state: VerificationState) -> ArtifactEditionRef {
    ArtifactEditionRef {
        name: receipt.name.clone(),
        version: receipt.version,
        sha256: receipt.sha256.clone(),
        media_type: receipt.media_type.clone(),
        surface: infer_surface_for_media_type(&receipt.name, &receipt.media_type),
        verification_state: state,
    }
}

#[allow(clippy::too_many_arguments)]
fn seal_and_verify_bundle(
    dir: &std::path::Path,
    project: &str,
    name: &str,
    dataset_digests: Vec<ArtifactRef>,
    files: &[(&str, &str, u64, VerificationState, Vec<u8>)],
    edge_pairs: &[(&str, &str)],
    metrics: BTreeMap<String, f64>,
    seeds: BTreeMap<String, u64>,
    metadata: BTreeMap<String, String>,
) -> String {
    let mut entries = BTreeMap::new();
    let mut payloads = BTreeMap::new();
    let mut artifact_digests = Vec::new();
    let mut refs = BTreeMap::new();
    let created = "1796526000".to_owned();
    for ds in &dataset_digests {
        entries.insert(
            format!("datasets/{}", ds.artifact_id),
            BundleEntry {
                artifact: ds.clone(),
                recorded_at: created.clone(),
                kind: EntryKind::Dataset {
                    license: metadata
                        .get("upstream_license")
                        .cloned()
                        .unwrap_or_else(|| "CC BY 4.0".into()),
                    policy: DatasetInclusionPolicy::NonRedistributableDigestRef {
                        acquisition: metadata.get("upstream_source").cloned().unwrap_or_default(),
                    },
                },
            },
        );
    }
    for (rel, media_type, version, verification_level, bytes) in files {
        let sha = format!("{:x}", Sha256::digest(bytes));
        let art = ArtifactRef {
            project_id: project.into(),
            artifact_id: (*rel).into(),
            version: *version,
            sha256: sha.clone(),
            size_bytes: bytes.len() as u64,
            media_type: (*media_type).into(),
            verification_level: *verification_level,
        };
        refs.insert(
            *rel,
            ProvenanceRef {
                source_kind: "publication".into(),
                source_id: (*rel).into(),
                project_id: project.into(),
                digest: Some(sha),
                tool_version: None,
                seed: None,
                recorded_at: Some(created.clone()),
            },
        );
        let entry_path = format!("artifacts/{rel}");
        artifact_digests.push(art.clone());
        entries.insert(
            entry_path.clone(),
            BundleEntry {
                artifact: art,
                recorded_at: created.clone(),
                kind: EntryKind::Artifact {
                    deterministic: true,
                },
            },
        );
        payloads.insert(entry_path, bytes.clone());
    }
    let provenance = edge_pairs
        .iter()
        .map(|(from, to)| ProvenanceEdge {
            from: refs[from].clone(),
            to: refs[to].clone(),
        })
        .collect();
    let manifest = BundleManifest {
        reproduction: ReproductionManifest {
            schema_version: 1,
            bundle_id: name.into(),
            project_id: project.into(),
            created_at: created,
            dataset_digests,
            artifact_digests,
            execution_receipts: vec![],
            environment_spec: BTreeMap::from([("runtime".into(), "athena-v0.6.0".into())]),
            includes_secrets: false,
        },
        project_metadata: metadata,
        kernels: vec![],
        packages: BTreeMap::new(),
        seeds,
        parameters: BTreeMap::new(),
        expected_metrics: metrics,
        receipts: vec![],
        provenance,
        entries,
    };
    let root = std::fs::canonicalize(dir).unwrap();
    let bundle_path = root.join(format!("{name}.athena"));
    BundleSnapshot { manifest, payloads }
        .export(&bundle_path)
        .unwrap();
    let preview = preview_bundle(&bundle_path).unwrap();
    assert_eq!(preview.manifest.reproduction.project_id, project);
    let raw = std::fs::read(&bundle_path).unwrap();
    format!("{:x}", Sha256::digest(&raw))
}

#[tokio::test]
#[cfg_attr(not(unix), ignore = "requires the Unix Python notebook adapter")]
async fn scenario_a_real_uci_emg_end_to_end_research() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("private/native.db");
    let store = DesktopStore::open(&db_path, None).unwrap();
    let blobs =
        ScientificBlobStore::open(&dir.path().join("scientific"), StoreQuota::default()).unwrap();
    let project = "scenario-a-emg";
    let session = "emg-session-1";
    let run_id = "emg-run-1";
    store.create_project(project, "Real UCI EMG Study").unwrap();
    store
        .create_session(project, session, "EMG Gesture Classification")
        .unwrap();
    store
        .journal()
        .begin_run(
            session,
            run_id,
            "공개 EMG 데이터셋을 찾아 전처리하고 근활성도 특징을 분석한 다음 동작 분류 모델을 비교해줘.",
        )
        .unwrap();

    let observed_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let obs_clone = observed_events.clone();
    let observer = move |ev: &athena_core::Event| {
        obs_clone.lock().unwrap().push(ev.kind.clone());
    };
    let emitter = ResearchEventEmitter::new(
        &store,
        project,
        session,
        "chief-orchestrator",
        run_id,
        Some(&observer),
    )
    .unwrap();

    // 1. Deferred Tool Discovery for the EMG goal
    let approval = RecordingApproval::allow();
    let tools = registered_tools(
        &store,
        project,
        session,
        Capabilities {
            attachment: None,
            approval: approval.clone(),
            browser: None,
            freecad: false,
        },
    )
    .unwrap();
    let access = Access {
        store: &store,
        project,
        tools: &tools,
    };
    let catalog = ResearchToolCatalog::new(access, session, &[], None).unwrap();
    let recommended = catalog.recommend_for_goal(
        "공개 EMG 데이터셋을 찾아 전처리하고 근활성도 특징을 분석한 다음 동작 분류 모델을 비교해줘.",
    );
    assert!(recommended
        .iter()
        .any(|s| s.category == ToolCategory::SignalAnalysis));
    assert!(recommended
        .iter()
        .any(|s| s.category == ToolCategory::PythonNotebook));
    emitter
        .emit(
            ResearchEventKind::ToolDiscovered,
            None,
            None,
            json!({"count": recommended.len(), "categories": ["signal_analysis", "python_notebook"]}),
        )
        .unwrap();

    // 2. Real Public UCI EMG Dataset Ingestion, Provenance Validation & Edition Pinning
    let config = EmgPreprocessConfig {
        dataset_id: "uci_emg_gestures_481".into(),
        origin: DataOrigin::RealPublic,
        source_url: UCI_EMG_SOURCE_URL.into(),
        license: "CC BY 4.0".into(),
        license_verified: true,
        expected_sha256: Some(UCI_EMG_SHA256.into()),
        sampling_rate_hz: Some(1000.0),
        units: Some("mV".into()),
        window_size: 16,
        step_size: 16,
        missing_policy: MissingPolicy::DropRow,
        require_labels: true,
    };
    let mut prepared = parse_and_preprocess_emg_csv(UCI_EMG_BYTES, &config).unwrap();
    prepared.provenance.validate().unwrap();
    prepared.provenance.require_real_data().unwrap();
    prepared
        .provenance
        .require_labeled_for_classification()
        .unwrap();
    assert_eq!(prepared.provenance.subject_ids.len(), 8);
    assert_eq!(prepared.provenance.channels.len(), 8);
    assert_eq!(prepared.provenance.labels.len(), 4);

    let (entry, prov_receipt) = register_emg_dataset_edition(
        &blobs,
        &store,
        project,
        "uci_emg_gestures_481",
        UCI_EMG_BYTES,
        &mut prepared.provenance,
    )
    .unwrap();
    assert_eq!(entry.version, 1);
    assert_eq!(entry.blob.sha256, UCI_EMG_SHA256);

    // 3. Subject-Disjoint Split (zero leakage across 8 real human subjects)
    let split = split_by_subject(&prepared.provenance.subject_ids, 0.5, 0.25, 42).unwrap();
    split.verify_disjoint().unwrap();
    assert_eq!(split.train_subjects.len(), 4);
    assert_eq!(split.validation_subjects.len(), 2);
    assert_eq!(split.test_subjects.len(), 2);

    let feature_csv = prepared.feature_table_csv(&split).unwrap();
    let feature_receipt = store
        .publish(
            project,
            "uci_emg_features.csv",
            "text/csv",
            None,
            feature_csv.as_bytes(),
        )
        .unwrap();
    let feature_ref = artifact_ref(&feature_receipt, VerificationState::IntegrityVerified);
    assert_eq!(feature_ref.surface, SurfaceTarget::SignalViewer);
    emitter
        .emit(
            ResearchEventKind::EvidenceOpened,
            Some(&feature_ref),
            None,
            json!({"dataset_id": "uci_emg_gestures_481", "license": "CC BY 4.0"}),
        )
        .unwrap();

    // 4. Dynamic ResearchPlan & DAG Compilation + Local Zero-Cost Routing Check
    let routes = ModelRoutingTable::local_ollama_default("qwen3:4b");
    let budget = ResearchBudget::default();
    routes.validate(&budget).unwrap();

    let plan = ResearchPlan {
        plan_id: "uci-emg-plan".into(),
        version: 1,
        parent_version: None,
        revision_reason: None,
        research_question: "Do 8-channel time-domain sEMG features outperform single-channel RMS for cross-subject hand gesture classification on UCI Dataset 481?".into(),
        retrieved_evidence: vec![EvidencePin {
            source_id: "uci-481".into(),
            reference: UCI_EMG_SOURCE_URL.into(),
            edition_sha256: Some(UCI_EMG_SHA256.into()),
        }],
        hypothesis: "Multi-channel RMS/MAV/WL/ZC features improve cross-subject balanced accuracy over ch1 RMS-only nearest centroid.".into(),
        required_datasets: vec![DatasetRequirement {
            dataset_id: "uci_emg_gestures_481".into(),
            requires_labels: true,
            requires_subject_split: true,
            allow_synthetic: false,
        }],
        required_tools: vec!["study_signal_rms".into(), "study_python_classification".into()],
        experiment_kind: ExperimentKind::Classification,
        baseline: "rms_only_nearest_centroid".into(),
        evaluation_metrics: vec!["balanced_accuracy".into(), "macro_f1".into()],
        seeds: vec![17, 42],
        verification_criteria: VerificationCriteria {
            min_improvement: Some(0.05),
            max_relative_error: None,
            require_fresh_replay: true,
            require_subject_disjoint: true,
        },
        steps: vec![
            PlanStep {
                id: "extract".into(),
                name: "Extract 8-channel EMG features".into(),
                role: Role::CodeExecution,
                kind: ExperimentKind::FeatureExtraction,
                tool_name: "study_signal_rms".into(),
                depends_on: vec![],
                parameters: json!({"window_size": 16, "step_size": 16}),
            },
            PlanStep {
                id: "classify".into(),
                name: "Compare gesture classifiers on unseen subjects".into(),
                role: Role::CodeExecution,
                kind: ExperimentKind::Classification,
                tool_name: "study_python_classification".into(),
                depends_on: vec!["extract".into()],
                parameters: json!({"seeds": [17, 42]}),
            },
        ],
        stop_conditions: StopConditions {
            max_failed_experiments: 1,
            stop_on_criteria_met: true,
            stop_on_budget_exhausted: true,
        },
    };
    let available_set: BTreeSet<String> = ["study_signal_rms", "study_python_classification"]
        .into_iter()
        .map(String::from)
        .collect();
    let cancel = CancellationToken::new();
    let mut dag = PlanValidator::validate_and_compile(&plan, &available_set, &cancel).unwrap();
    assert_eq!(dag.ready(), vec![0]);
    emitter
        .emit(
            ResearchEventKind::ResearchPlanned,
            None,
            None,
            json!({"plan_id": plan.plan_id, "version": plan.version, "steps": dag.nodes().len()}),
        )
        .unwrap();

    // Advance step 0 (feature extraction completed)
    let _t0 = dag.start(0).unwrap();
    dag.complete(0).unwrap();
    assert_eq!(dag.ready(), vec![1]);

    // 5. Execute Real Python Multi-Model Classification on Real UCI EMG Features
    let _t1 = dag.start(1).unwrap();
    emitter
        .emit(
            ResearchEventKind::ExperimentStarted,
            None,
            None,
            json!({"step_id": "classify", "seeds": [17, 42]}),
        )
        .unwrap();
    let runs = run_python_tabular_classification(
        &feature_csv,
        &plan.seeds,
        &cancel,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    dag.complete(1).unwrap();
    assert_eq!(dag.nodes()[1].status, TaskStatus::Completed);

    let mut ledger = ExperimentLedger::default();
    for run in &runs {
        ledger.record(run.clone()).unwrap();
    }
    assert_eq!(ledger.entries().len(), 2);

    // 6. Independent Verification (Fresh-Kernel Replay + Subject-Disjoint Audit + McNemar + Provenance)
    let schedule = SeedSchedule {
        seeds: plan.seeds.clone(),
        preregistered_metric: "balanced_accuracy".into(),
        minimum_improvement: 0.05,
    };
    let replay_report = verify_python_classification_replay(
        &feature_csv,
        &schedule,
        &runs,
        &cancel,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    assert_eq!(replay_report.total_seeds, 2);
    assert_eq!(replay_report.reproduced_seeds, 2);
    assert_eq!(replay_report.failed_seeds, 0);

    // Parse held-out predictions from first seed (long format: row_id,subject_id,split,model,actual,predicted)
    let pred_csv = runs[0].predictions_csv.as_deref().unwrap();
    let mut by_row: BTreeMap<String, (String, String, Option<String>, Option<String>)> =
        BTreeMap::new();
    for line in pred_csv.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() >= 6 && cols[2] == "test" {
            let entry = by_row
                .entry(cols[0].into())
                .or_insert_with(|| (cols[1].into(), cols[4].into(), None, None));
            if cols[3] == "baseline" {
                entry.2 = Some(cols[5].into());
            } else if cols[3] == "multifeature_centroid" {
                entry.3 = Some(cols[5].into());
            }
        }
    }
    let expected_test_rows = by_row.len();
    let classified_rows: Vec<ClassifiedRow> = by_row
        .into_values()
        .map(|(subject_id, actual, base, prop)| ClassifiedRow {
            subject_id,
            actual,
            baseline_predicted: base.expect("missing baseline prediction for test row"),
            proposed_predicted: prop.expect("missing proposed prediction for test row"),
        })
        .collect();
    assert_eq!(classified_rows.len(), expected_test_rows);
    assert!(!classified_rows.is_empty());
    let split_audit = verify_subject_split_leakage(&split, &classified_rows).unwrap();
    assert_eq!(split_audit.prediction_rows, classified_rows.len());
    let mcnemar = mcnemar_paired_comparison(&classified_rows).unwrap();

    // Publish report & verification editions
    let verify_bytes = serde_json::to_vec_pretty(&replay_report).unwrap();
    let verify_receipt = store
        .publish(
            project,
            "emg_verification_report.json",
            "application/json",
            None,
            &verify_bytes,
        )
        .unwrap();
    let verify_ref = artifact_ref(&verify_receipt, VerificationState::IndependentlyVerified);
    emitter
        .emit(
            ResearchEventKind::VerificationCompleted,
            Some(&verify_ref),
            None,
            json!({
                "reproduced_seeds": replay_report.reproduced_seeds,
                "mean_baseline": replay_report.mean_baseline,
                "mean_proposed": replay_report.mean_proposed,
                "mean_improvement": replay_report.mean_improvement,
                "mcnemar_p": mcnemar.exact_p_value,
            }),
        )
        .unwrap();

    let prov_audit = verify_artifact_editions(
        &store,
        project,
        &[
            prov_receipt.clone(),
            feature_receipt.clone(),
            verify_receipt.clone(),
        ],
    )
    .unwrap();
    assert!(prov_audit.verified);

    // 7. Seal & Verify Research Bundle
    let mut metrics = BTreeMap::new();
    if let Some(b) = replay_report.mean_baseline {
        metrics.insert("emg.mean_baseline_balanced_accuracy".into(), b);
    }
    if let Some(p) = replay_report.mean_proposed {
        metrics.insert("emg.mean_proposed_balanced_accuracy".into(), p);
    }
    let mut seeds = BTreeMap::new();
    seeds.insert("seed_0".into(), 17);
    seeds.insert("seed_1".into(), 42);
    let dataset_pin = ArtifactRef {
        project_id: project.into(),
        artifact_id: entry.dataset_id.clone(),
        version: u64::try_from(entry.version).unwrap(),
        sha256: entry.blob.sha256.clone(),
        size_bytes: entry.blob.size_bytes,
        media_type: entry.blob.media_type.clone(),
        verification_level: VerificationState::IntegrityVerified,
    };
    let bundle_sha = seal_and_verify_bundle(
        dir.path(),
        project,
        "scenario-a-emg",
        vec![dataset_pin],
        &[
            (
                "uci_emg_features.csv",
                "text/csv",
                feature_receipt.version,
                VerificationState::IntegrityVerified,
                feature_csv.into_bytes(),
            ),
            (
                "emg_verification_report.json",
                "application/json",
                verify_receipt.version,
                VerificationState::IndependentlyVerified,
                verify_bytes,
            ),
        ],
        &[("uci_emg_features.csv", "emg_verification_report.json")],
        metrics,
        seeds,
        BTreeMap::from([
            ("upstream_source".into(), UCI_EMG_SOURCE_URL.into()),
            ("upstream_license".into(), "CC BY 4.0".into()),
            (
                "upstream_archive_sha256".into(),
                "e82247b6478e5a1c5ad621c1f2cc1bb878547c51f01f4e6226abb2a4819ce4ee".into(),
            ),
        ]),
    );

    emitter
        .emit(
            ResearchEventKind::ResearchCompleted,
            None,
            None,
            json!({"bundle_sha256": bundle_sha}),
        )
        .unwrap();

    // 8. Restart Recovery: Reopen SQLite Store & Replay Persisted Research Events
    drop(store);
    let reopened = DesktopStore::open_existing(&db_path).unwrap();
    let replayed = replay_research_events(&reopened, project, session, 0).unwrap();
    assert_eq!(replayed.len(), 6);
    assert_eq!(replayed[0].kind, ResearchEventKind::ToolDiscovered);
    assert_eq!(
        replayed.last().unwrap().kind,
        ResearchEventKind::ResearchCompleted
    );

    eprintln!(
        "SCENARIO_A_EVIDENCE: dataset=uci_481(CC-BY-4.0) sha256={UCI_EMG_SHA256} subjects=8 split=(4/2/2) \
         python={} mean_baseline={:?} mean_proposed={:?} mean_improvement={:?} mcnemar_p={:.6} bundle_sha256={bundle_sha}",
        runs[0].python_version,
        replay_report.mean_baseline,
        replay_report.mean_proposed,
        replay_report.mean_improvement,
        mcnemar.exact_p_value,
    );
}

#[tokio::test]
async fn scenario_b_rc_filter_dynamic_ngspice_end_to_end_research() {
    if !athena_tooling::engineering_rc::ngspice_available() {
        eprintln!("Skipping Scenario B: ngspice not installed on host");
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("private/native.db");
    let store = DesktopStore::open(&db_path, None).unwrap();
    let project = "scenario-b-rc";
    let session = "rc-session-1";
    let run_id = "rc-run-1";
    store
        .create_project(project, "RC Filter Engineering Study")
        .unwrap();
    store
        .create_session(project, session, "RC Cutoff & Transient")
        .unwrap();
    store
        .journal()
        .begin_run(
            session,
            run_id,
            "RC 필터의 차단주파수와 과도응답을 조사하고 실제 시뮬레이션 결과를 이론값과 비교해줘.",
        )
        .unwrap();

    let emitter =
        ResearchEventEmitter::new(&store, project, session, "chief-orchestrator", run_id, None)
            .unwrap();

    // 1. Dynamic Tool Discovery (NOT calling RC optimizer directly — discovering ngspice_rc_analysis!)
    let approval = RecordingApproval::allow();
    let tools = registered_tools(
        &store,
        project,
        session,
        Capabilities {
            attachment: None,
            approval: approval.clone(),
            browser: None,
            freecad: false,
        },
    )
    .unwrap();
    let access = Access {
        store: &store,
        project,
        tools: &tools,
    };
    let catalog = ResearchToolCatalog::new(access, session, &[], None).unwrap();
    let recs = catalog.recommend_for_goal(
        "RC 필터의 차단주파수와 과도응답을 조사하고 실제 시뮬레이션 결과를 이론값과 비교해줘.",
    );
    assert!(recs.iter().any(|t| t.name == ngspice::NAME));
    assert!(catalog.is_executable(ngspice::NAME));

    // Deferred schema inspection before calling
    let inspected = catalog.inspect(ngspice::NAME).unwrap();
    assert_eq!(inspected.summary.category, ToolCategory::CircuitSimulation);
    assert_eq!(
        inspected.definition.parameters["properties"]["resistance_ohms"]["type"],
        "number"
    );
    let search_hits = catalog.search(&ToolSearchQuery {
        keyword: Some("ngspice".into()),
        category: Some(ToolCategory::CircuitSimulation),
        only_available: true,
    });
    assert_eq!(search_hits.len(), 1);

    emitter
        .emit(
            ResearchEventKind::ToolDiscovered,
            None,
            None,
            json!({"tool": ngspice::NAME, "category": "circuit_simulation"}),
        )
        .unwrap();

    // 2. Dynamic Research Plan & DAG Compilation
    let plan = ResearchPlan {
        plan_id: "rc-filter-plan".into(),
        version: 1,
        parent_version: None,
        revision_reason: None,
        research_question: "Does an ngspice simulation of a 1 kOhm, 1 uF RC low-pass filter match analytical cutoff f_c = 1/(2*pi*RC) and step time constant tau = RC within 0.5%?".into(),
        retrieved_evidence: vec![EvidencePin {
            source_id: "rc-theory".into(),
            reference: "First-order RC low-pass transfer function H(jw)=1/(1+jwRC) and step response V(t)=V0(1-e^(-t/RC))".into(),
            edition_sha256: None,
        }],
        hypothesis: "Simulated -3 dB cutoff frequency and 63.2% step time constant will agree with theory within 0.5% relative error.".into(),
        required_datasets: vec![],
        required_tools: vec![ngspice::NAME.into()],
        experiment_kind: ExperimentKind::RcCircuitSimulation,
        baseline: "analytical_rc_formulas".into(),
        evaluation_metrics: vec!["cutoff_relative_error".into(), "tau_relative_error".into()],
        seeds: vec![],
        verification_criteria: VerificationCriteria {
            min_improvement: None,
            max_relative_error: Some(0.005),
            require_fresh_replay: false,
            require_subject_disjoint: false,
        },
        steps: vec![PlanStep {
            id: "sim_rc".into(),
            name: "Run ngspice AC + Transient RC simulation".into(),
            role: Role::CodeExecution,
            kind: ExperimentKind::RcCircuitSimulation,
            tool_name: ngspice::NAME.into(),
            depends_on: vec![],
            parameters: json!({
                "resistance_ohms": 1000.0,
                "capacitance_farads": 1e-6,
                "step_voltage_v": 1.0,
                "ac_points_per_decade": 40,
                "transient_points": 200
            }),
        }],
        stop_conditions: StopConditions {
            max_failed_experiments: 1,
            stop_on_criteria_met: true,
            stop_on_budget_exhausted: true,
        },
    };
    let available: BTreeSet<String> = [ngspice::NAME.into()].into_iter().collect();
    let cancel = CancellationToken::new();
    let mut dag = PlanValidator::validate_and_compile(&plan, &available, &cancel).unwrap();
    emitter
        .emit(
            ResearchEventKind::ResearchPlanned,
            None,
            None,
            json!({"plan_id": plan.plan_id, "tool": ngspice::NAME}),
        )
        .unwrap();

    // 3. Execute Real ngspice via Shared Dispatcher with Explicit Approval
    let _tok = dag.start(0).unwrap();
    emitter
        .emit(
            ResearchEventKind::ApprovalRequested,
            None,
            None,
            json!({"tool": ngspice::NAME}),
        )
        .unwrap();

    let args = plan.steps[0].parameters.clone();
    let observed_tool_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let obs_t = observed_tool_events.clone();
    let receipt = execute_in_run_observed(
        access,
        Invocation {
            session,
            run: run_id,
            name: ngspice::NAME,
            arguments: &args,
        },
        &cancel,
        Instant::now() + Duration::from_secs(30),
        |ev| {
            obs_t.lock().unwrap().push(ev.kind.clone());
        },
    )
    .await
    .unwrap();
    dag.complete(0).unwrap();

    assert_eq!(
        approval.requests.lock().unwrap().as_slice(),
        &[ngspice::NAME]
    );
    assert!(receipt
        .editions
        .iter()
        .any(|e| e.name == "rc_simulation.json"));
    assert!(receipt.editions.iter().any(|e| e.name == "rc_response.svg"));
    assert!(receipt.editions.iter().any(|e| e.name == "rc_sweep.csv"));

    // 4. Independent Analytical Physics Verification (reopening exact published rc_simulation.json edition)
    let sim_edition = receipt
        .editions
        .iter()
        .find(|e| e.name == "rc_simulation.json")
        .unwrap();
    let (_, sim_raw) = store
        .publication(project, &sim_edition.name, sim_edition.version)
        .unwrap();
    let sim: RcFilterSimulation = serde_json::from_slice(&sim_raw).unwrap();
    let rc_verify = verify_rc_simulation(&sim, 0.005).unwrap();
    assert!(rc_verify.verified);
    assert!(rc_verify.cutoff_relative_error < 0.005);
    assert!(rc_verify.tau_relative_error < 0.005);
    assert!(rc_verify.rise_time_relative_error < 0.005);

    let editions_check = verify_artifact_editions(&store, project, &receipt.editions).unwrap();
    assert!(editions_check.verified);

    let svg_edition = receipt
        .editions
        .iter()
        .find(|e| e.name == "rc_response.svg")
        .unwrap();
    let svg_published_ref = artifact_ref(svg_edition, VerificationState::Published);
    let svg_verified_ref = artifact_ref(svg_edition, VerificationState::IndependentlyVerified);
    let conn = SurfaceConnection::for_artifact(project, session, &svg_published_ref);
    emitter
        .emit(
            ResearchEventKind::ArtifactPublished,
            Some(&svg_published_ref),
            Some(conn),
            json!({"tool": ngspice::NAME}),
        )
        .unwrap();
    emitter
        .emit(
            ResearchEventKind::VerificationCompleted,
            Some(&svg_verified_ref),
            None,
            json!({
                "verified": rc_verify.verified,
                "cutoff_relative_error": rc_verify.cutoff_relative_error,
                "tau_relative_error": rc_verify.tau_relative_error,
                "max_transient_voltage_relative_error": rc_verify.max_transient_voltage_relative_error,
            }),
        )
        .unwrap();

    // 5. Seal & Verify Research Bundle
    let (_, svg_bytes) = store
        .publication(project, &svg_edition.name, svg_edition.version)
        .unwrap();
    let sim_bytes = serde_json::to_vec_pretty(&sim).unwrap();
    let verify_bytes = serde_json::to_vec_pretty(&rc_verify).unwrap();
    let mut metrics = BTreeMap::new();
    metrics.insert("rc.measured_cutoff_hz".into(), sim.measured_cutoff_hz);
    metrics.insert("rc.theoretical_cutoff_hz".into(), sim.theoretical_cutoff_hz);
    metrics.insert("rc.measured_tau_s".into(), sim.measured_tau_s);
    metrics.insert(
        "rc.cutoff_relative_error".into(),
        rc_verify.cutoff_relative_error,
    );
    let bundle_sha = seal_and_verify_bundle(
        dir.path(),
        project,
        "scenario-b-rc",
        vec![],
        &[
            (
                "rc_simulation.json",
                "application/json",
                sim_edition.version,
                VerificationState::Published,
                sim_bytes,
            ),
            (
                "rc_response.svg",
                "image/svg+xml",
                svg_edition.version,
                VerificationState::Published,
                svg_bytes,
            ),
            (
                "rc_verification.json",
                "application/json",
                1,
                VerificationState::IndependentlyVerified,
                verify_bytes,
            ),
        ],
        &[
            ("rc_simulation.json", "rc_verification.json"),
            ("rc_simulation.json", "rc_response.svg"),
        ],
        metrics,
        BTreeMap::new(),
        BTreeMap::from([
            ("ngspice_program_sha256".into(), sim.program_sha256.clone()),
            ("ngspice_netlist_sha256".into(), sim.netlist_sha256.clone()),
        ]),
    );
    emitter
        .emit(
            ResearchEventKind::ResearchCompleted,
            None,
            None,
            json!({"bundle_sha256": bundle_sha}),
        )
        .unwrap();

    // 6. Restart Recovery Check
    drop(store);
    let reopened = DesktopStore::open_existing(&db_path).unwrap();
    let replayed = replay_research_events(&reopened, project, session, 0).unwrap();
    assert_eq!(replayed.len(), 6);
    assert_eq!(replayed[0].kind, ResearchEventKind::ToolDiscovered);
    assert_eq!(
        replayed.last().unwrap().kind,
        ResearchEventKind::ResearchCompleted
    );

    eprintln!(
        "SCENARIO_B_EVIDENCE: tool={} cutoff_meas={:.6}Hz cutoff_theory={:.6}Hz err={:.6}% \
         tau_meas={:.6}ms tau_theory={:.6}ms err={:.6}% max_transient_err={:.6}% \
         program_sha256={} netlist_sha256={} bundle_sha256={bundle_sha}",
        ngspice::NAME,
        sim.measured_cutoff_hz,
        sim.theoretical_cutoff_hz,
        rc_verify.cutoff_relative_error * 100.0,
        sim.measured_tau_s * 1e3,
        sim.theoretical_tau_s * 1e3,
        rc_verify.tau_relative_error * 100.0,
        rc_verify.max_transient_voltage_relative_error * 100.0,
        sim.program_sha256,
        sim.netlist_sha256,
    );
}
