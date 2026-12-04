use athena_core::{EngineError, ToolDefinition};
use athena_runtime::{
    chat_tools::{
        approval::{ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision},
        csv::{Csv, NAME},
        dispatch::{
            discover, execute, execute_in_run, execute_in_run_observed, ExecutionReceipt,
            Invocation,
        },
        registered, Access, Artifact, Call, Capabilities, Output, Scope, Tool,
    },
    CancellationToken,
};
use athena_storage::{
    publication::{Publication, Receipt},
    DesktopStore,
};
use serde_json::{json, Value};
use std::{
    future::pending,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

const CSV: &[u8] = b"reading,condition\n4,a\n,b\n10,c\n16,d\n";
const REPORT: &str = "trial-analysis.json";

struct Fixture {
    _dir: tempfile::TempDir,
    db: PathBuf,
    store: DesktopStore,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("private/native.db");
        let store = DesktopStore::open(&db, None).unwrap();
        store.create_project("study", "Study").unwrap();
        store.create_session("study", "work", "Work").unwrap();
        Self {
            _dir: dir,
            db,
            store,
        }
    }

    fn attach(&self, bytes: &[u8]) -> Receipt {
        self.store
            .publish_chat_attachment(
                "study",
                "work",
                Publication {
                    name: "trial.csv",
                    media_type: "text/csv",
                    bytes,
                },
            )
            .unwrap()
    }
}

fn access<'a>(store: &'a DesktopStore, tools: &'a [Box<dyn Tool>]) -> Access<'a> {
    Access {
        store,
        project: "study",
        tools,
    }
}

async fn run(
    access: Access<'_>,
    id: &str,
    arguments: &Value,
    cancel: &CancellationToken,
) -> Result<ExecutionReceipt, EngineError> {
    execute(
        access,
        Invocation {
            session: "work",
            run: id,
            name: NAME,
            arguments,
        },
        cancel,
        Instant::now() + Duration::from_secs(5),
    )
    .await
}

async fn run_in_lease(
    access: Access<'_>,
    id: &str,
    arguments: &Value,
    cancel: &CancellationToken,
) -> Result<ExecutionReceipt, EngineError> {
    execute_in_run(
        access,
        Invocation {
            session: "work",
            run: id,
            name: NAME,
            arguments,
        },
        cancel,
        Instant::now() + Duration::from_secs(5),
    )
    .await
}

struct Approval {
    decision: Option<Decision>,
    requested: Mutex<Vec<ApprovalRequest>>,
    entered: Notify,
}

impl Approval {
    fn new(decision: Option<Decision>) -> Arc<Self> {
        Arc::new(Self {
            decision,
            requested: Mutex::new(Vec::new()),
            entered: Notify::new(),
        })
    }
}

impl ApprovalBroker for Approval {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            self.requested.lock().unwrap().push(request.clone());
            self.entered.notify_one();
            match self.decision {
                Some(decision) => Ok(decision),
                None => pending().await,
            }
        })
    }
}

#[tokio::test]
async fn discovery_dispatch_and_reopen_preserve_the_approved_csv_edition() {
    let fixture = Fixture::new();
    let first = fixture.attach(CSV);
    let newer = fixture.attach(b"reading\n99\n");
    assert_eq!(newer.version, 2);
    let broker = Approval::new(Some(Decision::Approve));
    let tools = registered(
        &fixture.store,
        "study",
        "work",
        Capabilities {
            attachment: Some(first.clone()),
            approval: broker.clone(),
            browser: None,
            freecad: false,
        },
    )
    .unwrap();
    let selected = access(&fixture.store, &tools);
    let definitions = discover(selected, "work").unwrap();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].name, NAME);
    assert_eq!(
        definitions[0].parameters["properties"]["column"]["type"],
        "string"
    );
    assert!(broker.requested.lock().unwrap().is_empty());
    let arguments = json!({"column":"reading"});
    let cancel = CancellationToken::new();
    let receipt = run(selected, "measure", &arguments, &cancel).await.unwrap();
    assert_eq!(receipt.result["statistics"][0]["mean"], 10.0);
    assert_eq!(receipt.result["statistics"][0]["missing"], 1);
    assert_eq!(receipt.editions.len(), 1);
    assert_eq!(receipt.editions[0].run.as_deref(), Some("measure"));
    assert_eq!(receipt.editions[0].session.as_deref(), Some("work"));
    let requested = broker.requested.lock().unwrap()[0].clone();
    assert_eq!(requested.tool, NAME);
    assert_eq!(requested.project, "study");
    assert_eq!(requested.session, "work");
    assert_eq!(requested.run, "measure");
    assert_eq!(requested.arguments, arguments);
    assert_eq!(requested.subject, json!(first));

    drop(fixture.store);
    let reopened = DesktopStore::open(&fixture.db, None).unwrap();
    assert_eq!(
        run(access(&reopened, &tools), "measure", &arguments, &cancel)
            .await
            .unwrap_err()
            .code,
        "duplicate_run"
    );
    assert_eq!(broker.requested.lock().unwrap().len(), 1);
    let (edition, bytes) = reopened.publication("study", REPORT, 1).unwrap();
    assert_eq!(edition, receipt.editions[0]);
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["source"], json!(first));
    assert_eq!(report["result"], receipt.result);
    let events = reopened.journal().replay("work", 0).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        ["run.started", "tool.started", "run.completed"]
    );
    assert_eq!(
        events[1].payload["argumentsSha256"],
        receipt.arguments_sha256
    );
    let terminal = &events[2];
    assert_eq!(terminal.seq, receipt.journal_sequence);
    assert_eq!(terminal.payload["result"], receipt.result);
    assert_eq!(
        terminal.payload["workflowReceipt"]["editions"],
        json!(receipt.editions)
    );
    assert!(reopened.journal().history("work").unwrap().is_empty());
    assert_eq!(
        reopened.publication("study", REPORT, 2).unwrap_err().code,
        "publication_not_found"
    );
}

#[tokio::test]
async fn invalid_scope_arguments_and_operator_denial_do_not_publish() {
    let fixture = Fixture::new();
    fixture.store.create_project("other", "Other").unwrap();
    fixture
        .store
        .create_session("study", "elsewhere", "Other conversation")
        .unwrap();
    let denied = Approval::new(Some(Decision::Deny));
    let tools: [Box<dyn Tool>; 1] = [Box::new(Csv {
        source: fixture.attach(CSV),
        approve: denied.clone(),
    })];
    let selected = access(&fixture.store, &tools);
    let arguments = json!({});
    let cancel = CancellationToken::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let foreign = Access {
        project: "other",
        ..selected
    };
    assert_eq!(
        discover(foreign, "work").unwrap_err().code,
        "session_not_found"
    );
    assert_eq!(
        run(foreign, "wrong-project", &arguments, &cancel)
            .await
            .unwrap_err()
            .code,
        "session_not_found"
    );
    assert_eq!(
        execute(
            selected,
            Invocation {
                session: "work",
                run: "hidden-tool",
                name: "unregistered",
                arguments: &arguments
            },
            &cancel,
            deadline
        )
        .await
        .unwrap_err()
        .code,
        "tool_denied"
    );
    assert_eq!(
        run(selected, "bad-object", &json!([]), &cancel)
            .await
            .unwrap_err()
            .code,
        "invalid_call"
    );
    assert_eq!(
        run(selected, "bad-column", &json!({"column":1}), &cancel)
            .await
            .unwrap_err()
            .code,
        "invalid_csv"
    );
    assert_eq!(
        execute(
            selected,
            Invocation {
                session: "elsewhere",
                run: "wrong-attachment",
                name: NAME,
                arguments: &arguments
            },
            &cancel,
            deadline
        )
        .await
        .unwrap_err()
        .code,
        "invalid_attachment"
    );
    assert!(denied.requested.lock().unwrap().is_empty());
    assert_eq!(
        run(selected, "denied", &arguments, &cancel)
            .await
            .unwrap_err()
            .code,
        "approval_declined"
    );
    assert_eq!(denied.requested.lock().unwrap().len(), 1);
    assert_eq!(
        fixture
            .store
            .publication("study", REPORT, 1)
            .unwrap_err()
            .code,
        "publication_not_found"
    );
    let events = fixture.store.journal().replay("work", 0).unwrap();
    assert_eq!(events.last().unwrap().kind, "run.failed");
    assert_eq!(events.last().unwrap().payload["code"], "approval_declined");
}

#[tokio::test]
async fn pending_approval_keeps_exclusive_lease_and_is_cancelled_and_timed_out() {
    let fixture = Fixture::new();
    let broker = Approval::new(None);
    let tools: [Box<dyn Tool>; 1] = [Box::new(Csv {
        source: fixture.attach(CSV),
        approve: broker.clone(),
    })];
    let selected = access(&fixture.store, &tools);
    let other_writer = DesktopStore::open(&fixture.db, None).unwrap();
    let cancel = CancellationToken::new();
    let arguments = json!({});
    let mut active = Box::pin(run(selected, "pending", &arguments, &cancel));
    tokio::select! {
        _ = broker.entered.notified() => {},
        result = &mut active => panic!("Approval completed early: {result:?}"),
    }
    assert_eq!(
        run(
            access(&other_writer, &tools),
            "competing",
            &arguments,
            &cancel
        )
        .await
        .unwrap_err()
        .code,
        "session_busy"
    );
    cancel.cancel();
    assert_eq!(active.await.unwrap_err().code, "cancelled");
    let events = fixture.store.journal().replay("work", 0).unwrap();
    assert_eq!(events.last().unwrap().kind, "run.cancelled");

    let cancel = CancellationToken::new();
    let deadline = Instant::now() + Duration::from_millis(80);
    assert_eq!(
        execute(
            selected,
            Invocation {
                session: "work",
                run: "deadline",
                name: NAME,
                arguments: &arguments
            },
            &cancel,
            deadline
        )
        .await
        .unwrap_err()
        .code,
        "timeout"
    );
    assert_eq!(
        fixture
            .store
            .journal()
            .replay("work", 0)
            .unwrap()
            .last()
            .unwrap()
            .payload["code"],
        "timeout"
    );
    assert_eq!(
        fixture
            .store
            .publication("study", REPORT, 1)
            .unwrap_err()
            .code,
        "publication_not_found"
    );
}

struct FixtureTool(Vec<&'static str>);

impl Tool for FixtureTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Fixture output".into(),
            parameters: json!({"type":"object"}),
        }
    }

    fn call<'a>(&'a self, _: &'a Value, _: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            Ok(Output {
                result: json!("done"),
                artifacts: self
                    .0
                    .iter()
                    .map(|&name| Artifact {
                        name: name.into(),
                        media_type: "text/plain",
                        bytes: b"result".to_vec(),
                    })
                    .collect(),
            })
        })
    }
}

#[tokio::test]
async fn zero_editions_complete_and_invalid_editions_fail_as_a_bundle() {
    let fixture = Fixture::new();
    let cancel = CancellationToken::new();
    let arguments = json!({});
    let empty: [Box<dyn Tool>; 1] = [Box::new(FixtureTool(vec![]))];
    let receipt = run(
        access(&fixture.store, &empty),
        "no-edition",
        &arguments,
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(receipt.result, "done");
    assert!(receipt.editions.is_empty());
    let broken: [Box<dyn Tool>; 1] = [Box::new(FixtureTool(vec!["valid.txt", "../invalid"]))];
    assert_eq!(
        run(
            access(&fixture.store, &broken),
            "invalid-edition",
            &arguments,
            &cancel
        )
        .await
        .unwrap_err()
        .code,
        "invalid_publication"
    );
    assert_eq!(
        fixture
            .store
            .publication("study", "valid.txt", 1)
            .unwrap_err()
            .code,
        "publication_not_found"
    );
    let duplicates: [Box<dyn Tool>; 2] =
        [Box::new(FixtureTool(vec![])), Box::new(FixtureTool(vec![]))];
    assert_eq!(
        discover(access(&fixture.store, &duplicates), "work")
            .unwrap_err()
            .code,
        "invalid_tool_registry"
    );
    assert_eq!(
        run(
            access(&fixture.store, &duplicates),
            "ambiguous",
            &arguments,
            &cancel
        )
        .await
        .unwrap_err()
        .code,
        "invalid_tool_registry"
    );
}

#[tokio::test]
async fn shared_dispatch_reuses_the_chief_lease_and_commits_exact_tool_receipts() {
    let fixture = Fixture::new();
    let journal = fixture.store.journal();
    journal
        .begin_run("work", "chief-run", "Study this.")
        .unwrap();
    let broker = Approval::new(Some(Decision::Approve));
    let tools: [Box<dyn Tool>; 1] = [Box::new(Csv {
        source: fixture.attach(CSV),
        approve: broker.clone(),
    })];
    let selected = access(&fixture.store, &tools);
    let cancel = CancellationToken::new();
    let arguments = json!({"column":"reading"});
    let first = run_in_lease(selected, "chief-run", &arguments, &cancel)
        .await
        .unwrap();
    let observer = DesktopStore::open(&fixture.db, None).unwrap();
    let observed = Mutex::new(Vec::new());
    let second = execute_in_run_observed(
        selected,
        Invocation {
            session: "work",
            run: "chief-run",
            name: NAME,
            arguments: &arguments,
        },
        &cancel,
        Instant::now() + Duration::from_secs(5),
        |event| {
            let replay = observer.journal().replay("work", event.seq - 1).unwrap();
            assert_eq!(replay.as_slice(), std::slice::from_ref(event));
            observed.lock().unwrap().push(event.clone());
        },
    )
    .await
    .unwrap();
    assert_eq!(broker.requested.lock().unwrap().len(), 2);
    assert_eq!(first.result["statistics"][0]["mean"], 10.0);
    assert_eq!(second.result, first.result);

    let events = observer.journal().replay("work", 0).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        [
            "run.started",
            "tool.started",
            "tool.completed",
            "tool.started",
            "tool.completed"
        ]
    );
    assert_eq!(observed.lock().unwrap().as_slice(), &events[3..5]);
    assert_ne!(events[1].payload["id"], events[3].payload["id"]);
    for (version, receipt, pair) in [(1, first, &events[1..3]), (2, second, &events[3..5])] {
        let [started, completed] = pair else {
            unreachable!()
        };
        assert!(started.payload["id"].is_string());
        assert_eq!(completed.payload["id"], started.payload["id"]);
        assert_eq!(completed.payload["source"], "study");
        assert_eq!(completed.payload["round"], 1);
        assert_eq!(completed.payload["result"], receipt.result);
        assert_eq!(
            completed.payload["argumentsSha256"],
            receipt.arguments_sha256
        );
        assert_eq!(
            completed.payload["workflowReceipt"]["editions"],
            json!(receipt.editions)
        );
        assert_eq!(completed.seq, receipt.journal_sequence);
        let (edition, bytes) = observer.publication("study", REPORT, version).unwrap();
        assert_eq!(edition, receipt.editions[0]);
        assert_eq!(edition.run.as_deref(), Some("chief-run"));
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["result"],
            receipt.result
        );
    }
    journal
        .complete("work", "chief-run", &[], &json!({}))
        .unwrap();
}

#[tokio::test]
async fn shared_dispatch_rejects_unowned_or_standalone_leases_before_approval() {
    let fixture = Fixture::new();
    let journal = fixture.store.journal();
    let broker = Approval::new(Some(Decision::Approve));
    let tools: [Box<dyn Tool>; 1] = [Box::new(Csv {
        source: fixture.attach(CSV),
        approve: broker.clone(),
    })];
    let selected = access(&fixture.store, &tools);
    let observer = DesktopStore::open(&fixture.db, None).unwrap();
    let cancel = CancellationToken::new();
    let arguments = json!({});
    assert_eq!(
        run_in_lease(selected, "missing", &arguments, &cancel)
            .await
            .unwrap_err()
            .code,
        "inactive_run"
    );
    journal
        .begin_run("work", "chief-run", "Study this.")
        .unwrap();
    for (selected, run) in [
        (selected, "unrelated"),
        (access(&observer, &tools), "chief-run"),
    ] {
        assert_eq!(
            run_in_lease(selected, run, &arguments, &cancel)
                .await
                .unwrap_err()
                .code,
            "inactive_run"
        );
    }
    assert_eq!(journal.replay("work", 0).unwrap().len(), 1);
    journal
        .complete("work", "chief-run", &[], &json!({}))
        .unwrap();
    journal.begin_tool_run("work", "direct-run", NAME).unwrap();
    assert_eq!(
        run_in_lease(selected, "direct-run", &arguments, &cancel)
            .await
            .unwrap_err()
            .code,
        "inactive_run"
    );
    assert_eq!(journal.replay("work", 0).unwrap().len(), 3);
    assert!(broker.requested.lock().unwrap().is_empty());
    journal
        .complete("work", "direct-run", &[], &json!({}))
        .unwrap();
}

#[tokio::test]
async fn shared_dispatch_cancellation_and_invalid_output_leave_the_chief_run_active() {
    let fixture = Fixture::new();
    let journal = fixture.store.journal();
    journal
        .begin_run("work", "chief-run", "Study this.")
        .unwrap();
    let broker = Approval::new(None);
    let tools: [Box<dyn Tool>; 1] = [Box::new(Csv {
        source: fixture.attach(CSV),
        approve: broker.clone(),
    })];
    let cancel = CancellationToken::new();
    let arguments = json!({});
    let mut active = Box::pin(run_in_lease(
        access(&fixture.store, &tools),
        "chief-run",
        &arguments,
        &cancel,
    ));
    tokio::select! {
        _ = broker.entered.notified() => {},
        result = &mut active => panic!("Approval completed early: {result:?}"),
    }
    cancel.cancel();
    assert_eq!(active.await.unwrap_err().code, "cancelled");

    let broken: [Box<dyn Tool>; 1] = [Box::new(FixtureTool(vec!["valid.txt", "../invalid"]))];
    let cancel = CancellationToken::new();
    assert_eq!(
        run_in_lease(
            access(&fixture.store, &broken),
            "chief-run",
            &arguments,
            &cancel
        )
        .await
        .unwrap_err()
        .code,
        "invalid_publication"
    );
    for name in [REPORT, "valid.txt"] {
        assert_eq!(
            fixture
                .store
                .publication("study", name, 1)
                .unwrap_err()
                .code,
            "publication_not_found"
        );
    }
    let events = journal.replay("work", 0).unwrap();
    assert_eq!(events.len(), 5);
    let (pairs, trailing) = events[1..].as_chunks::<2>();
    assert!(trailing.is_empty());
    for (pair, code) in pairs.iter().zip(["cancelled", "invalid_publication"]) {
        assert_eq!(pair[0].kind, "tool.started");
        assert_eq!(pair[1].kind, "tool.failed");
        assert_eq!(pair[0].payload["id"], pair[1].payload["id"]);
        assert_eq!(pair[1].payload["code"], code);
    }
    journal
        .complete("work", "chief-run", &[], &json!({}))
        .unwrap();
}
