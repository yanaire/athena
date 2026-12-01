use athena_research::{scheduled_measurement, trial};
use athena_storage::{publication::Receipt, reminder, BotDraft, BotRole, DesktopStore};
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn plan(store: &DesktopStore, project: &str, values: Vec<f64>) -> Receipt {
    trial::plan(
        store,
        project,
        trial::PlanInput {
            goal: "Summarize the synthetic samples".into(),
            values,
            units: "mV".into(),
            expected_mean: 4.0,
            tolerance: 0.0,
            synthetic: true,
            worker: "worker".into(),
            reviewer: "reviewer".into(),
            model: "unused-local-model".into(),
        },
    )
    .unwrap()
}

fn cli(db: &Path, project: &str, verb: &str, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_athena-native"))
        .args(["schedule", verb, "--db"])
        .arg(db)
        .args(["--project", project])
        .args(extra)
        .output()
        .unwrap()
}

fn success(output: std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn recurring_analysis_pins_exact_bytes_and_survives_cli_process_restarts() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("private/scheduler.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    for project in ["study", "other"] {
        store.create_project(project, project).unwrap();
        for (id, role) in [("worker", BotRole::Worker), ("reviewer", BotRole::Reviewer)] {
            store
                .create_bot(
                    project,
                    id,
                    BotDraft {
                        name: id,
                        role,
                        instructions: "",
                        enabled: true,
                    },
                )
                .unwrap();
        }
    }
    let original = plan(&store, "study", vec![2.0, 4.0, 6.0]);
    let newer = plan(&store, "study", vec![100.0, 200.0, 300.0]);
    let other = plan(&store, "other", vec![7.0, 8.0, 9.0]);

    let request = |digest| {
        cli(
            &db,
            "study",
            "create-measurement",
            &[
                "--every-seconds",
                "600",
                "--plan-version",
                "1",
                "--plan-sha256",
                digest,
            ],
        )
    };
    let rejected = request(&newer.sha256);
    assert!(!rejected.status.success());
    let rejected: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert_eq!(rejected["code"], "measurement_source_mismatch");
    assert_eq!(
        success(cli(&db, "study", "list-measurements", &[])),
        json!([])
    );
    let approved = success(request(&original.sha256));
    assert_eq!(approved["planSha256"], original.sha256);

    // Seed an overdue schedule at a controlled admission time. Each tick below is a new process.
    let admitted_at = reminder::now().unwrap() - 1920;
    let due = scheduled_measurement::create(
        &store,
        "study",
        original.version,
        &original.sha256,
        600,
        admitted_at,
    )
    .unwrap();
    scheduled_measurement::create(
        &store,
        "other",
        other.version,
        &other.sha256,
        600,
        admitted_at,
    )
    .unwrap();
    drop(store);

    let first = success(cli(&db, "study", "tick-measurements", &[]));
    let first = first.as_array().unwrap();
    assert_eq!(first.len(), 1);
    let occurrence = &first[0];
    assert_eq!(occurrence["scheduleId"], due.id);
    assert_eq!(occurrence["dueAt"], admitted_at + 600);
    let recorded_at = occurrence["recordedAt"].as_i64().unwrap();
    assert!(recorded_at >= admitted_at + 1800);
    assert_eq!(occurrence["planSha256"], original.sha256);
    assert_eq!(occurrence["outcome"]["state"], "published");
    assert_eq!(
        success(cli(&db, "study", "tick-measurements", &[])),
        json!([])
    );
    let history = success(cli(&db, "study", "measurement-receipts", &[]));
    assert_eq!(history["occurrences"], json!(first));
    let after = history["nextCursor"].as_i64().unwrap().to_string();
    assert_eq!(
        success(cli(
            &db,
            "study",
            "measurement-receipts",
            &["--after", &after]
        ))["occurrences"],
        json!([])
    );
    assert_eq!(
        success(cli(&db, "other", "measurement-receipts", &[]))["occurrences"],
        json!([])
    );

    let output: Receipt =
        serde_json::from_value(occurrence["outcome"]["publication"].clone()).unwrap();
    let store = DesktopStore::open_existing(&db).unwrap();
    let (stored, bytes) = store
        .publication("study", &output.name, output.version)
        .unwrap();
    assert_eq!(stored, output);
    assert!(store
        .publication("other", &output.name, output.version)
        .is_err());
    let analysis: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(analysis["plan"], json!(original));
    assert_eq!(analysis["due_at"], occurrence["dueAt"]);
    assert_eq!(analysis["recorded_at"], occurrence["recordedAt"]);
    assert_eq!(
        analysis["statistics"],
        json!({"count":3,"mean":4.0,"min":2.0,"max":6.0})
    );
    assert_eq!(analysis["classification"], "deterministic_analysis");
    assert_eq!(analysis["independent_verification"], false);
    let current = store
        .measurement_schedules("study")
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.id == due.id)
        .unwrap();
    assert_eq!(current.next_due_at, admitted_at + 2400);
    assert_eq!(
        success(cli(
            &db,
            "other",
            "disable-measurement",
            &["--schedule", &due.id]
        )),
        false
    );
    assert_eq!(
        success(cli(
            &db,
            "study",
            "disable-measurement",
            &["--schedule", &due.id]
        )),
        true
    );
    assert_eq!(
        success(cli(
            &db,
            "study",
            "disable-measurement",
            &["--schedule", approved["id"].as_str().unwrap()]
        )),
        true
    );
    assert!(
        scheduled_measurement::tick(&store, Some("study"), current.next_due_at)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        success(cli(&db, "study", "measurement-receipts", &[]))["occurrences"],
        json!(first)
    );
}
