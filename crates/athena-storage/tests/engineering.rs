use athena_core::engineering::{
    Environment, ExecutionRequest, ExecutionResult, ExecutionStatus, Invocation, PluginPin,
    RuntimeKind, SurfaceKind,
};
use athena_storage::{engineering::Claim, publication::Publication, DesktopStore};
use serde_json::{json, to_value};

fn record(id: &str, run: &str, pin: PluginPin) -> ExecutionResult {
    ExecutionResult {
        execution_id: id.into(),
        request: ExecutionRequest {
            project_id: "p".into(),
            session_id: "s".into(),
            run_id: run.into(),
            bot_id: None,
            invocation: Invocation {
                plugin: pin,
                tool_id: "fixture".into(),
                parameters: json!({}),
                inputs: vec![],
                timeout_ms: None,
                idempotency_key: id.into(),
            },
        },
        approval_sha256: "a".repeat(64),
        status: ExecutionStatus::Running,
        duration_ms: None,
        environment: Environment {
            runtime: RuntimeKind::NativeRust,
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            backend: "cpu".into(),
            process_policy: "storage contract fixture".into(),
            executable_version: "fixture".into(),
            executable_sha256: "b".repeat(64),
            packages: Default::default(),
        },
        structured_content: None,
        inputs: vec![],
        files: vec![],
        surfaces: vec![],
        verification: vec![],
        log: None,
        execution_receipt: None,
        error_code: None,
    }
}

#[test]
fn policy_claim_publication_and_recovery_share_the_same_scope() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    for (project, session) in [("p", "s"), ("other", "t")] {
        store.create_project(project, project).unwrap();
        store.create_session(project, session, session).unwrap();
    }
    let pin = PluginPin {
        id: "test".into(),
        version: "1.0.0".into(),
        sha256: "c".repeat(64),
    };
    let first = store.configure_engineering("p", &pin, 0, true).unwrap();
    let policy = store.configure_engineering("p", &pin, 1, true).unwrap();
    assert!(store
        .engineering_policy("other", &pin.id)
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .configure_engineering("p", &pin, 1, false)
            .unwrap_err()
            .code,
        "engineering_policy_changed"
    );
    store.journal().begin_run("s", "run-a", "test").unwrap();
    let mut result = record("first", "run-a", pin.clone());
    assert_eq!(
        store
            .claim_engineering(&result, "same", &first)
            .err()
            .unwrap()
            .code,
        "engineering_policy_changed"
    );
    assert!(matches!(
        store.claim_engineering(&result, "same", &policy).unwrap(),
        Claim::Started
    ));
    assert!(matches!(
        store.claim_engineering(&result, "same", &policy).unwrap(),
        Claim::Recorded(_)
    ));
    assert_eq!(
        store
            .claim_engineering(&result, "other", &policy)
            .err()
            .unwrap()
            .code,
        "engineering_idempotency_conflict"
    );

    let valid = || Publication {
        name: "science.csv",
        media_type: "text/csv",
        bytes: b"x\n1\n",
    };
    let invalid = Publication {
        name: "../escape.csv",
        ..valid()
    };
    result.status = ExecutionStatus::Completed;
    assert!(store
        .finish_engineering(
            &mut result,
            &[
                (valid(), SurfaceKind::DataTable),
                (invalid, SurfaceKind::DataTable),
            ]
        )
        .is_err());
    assert!(store
        .publications_page("p", None)
        .unwrap()
        .editions
        .is_empty());
    store
        .finish_engineering(&mut result, &[(valid(), SurfaceKind::DataTable)])
        .unwrap();
    assert_eq!(result.files.len(), 2);
    assert!(store.publication("other", "science.csv", 1).is_err());
    assert!(store.engineering_executions("other", "s").is_err());
    store
        .journal()
        .complete("s", "run-a", &[], &json!({}))
        .unwrap();

    store.journal().begin_run("s", "run-b", "test").unwrap();
    let interrupted = record("second", "run-b", pin);
    assert!(matches!(
        store
            .claim_engineering(&interrupted, "second", &policy)
            .unwrap(),
        Claim::Started
    ));
    drop(store);
    let store = DesktopStore::open_existing(&db).unwrap();
    let records = store.engineering_executions("p", "s").unwrap();
    assert_eq!(records[0].status, ExecutionStatus::Interrupted);
    assert!(records[0].files.is_empty());
    assert_eq!(to_value(&records[1]).unwrap(), to_value(&result).unwrap());
}

#[test]
fn workspace_execution_limit_spans_separately_opened_stores() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("private/workspace.sqlite");
    let a = DesktopStore::open(&db, None).unwrap();
    let b = DesktopStore::open_existing(&db).unwrap();
    let first = a.engineering_slot().unwrap();
    let _second = b.engineering_slot().unwrap();
    assert_eq!(a.engineering_slot().unwrap_err().code, "engineering_busy");
    drop(first);
    assert!(b.engineering_slot().is_ok());
}
