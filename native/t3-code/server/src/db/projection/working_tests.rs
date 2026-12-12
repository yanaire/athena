//! The Working shelf counts live tasks even before the parent run ends.
use super::*;
use crate::{Options, Workspace, auth, server};

#[tokio::test]
async fn working_shell_updates_the_badge_without_a_pending_task_list() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let ui = Workspace(server::open_control(
        Options::new(project, root.path().join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?);
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let mut changes = ui.revisions();
    for (a, b, expected) in [
        ("running", "pending", Some(json!(2))),
        ("completed", "waiting", Some(json!(1))),
        ("completed", "completed", None),
    ] {
        ui.0.database.transaction(|db, _| {
            let mut p = Projection::load(db, &thread)?;
            if p.rows("runs").is_empty() {
                p.add(
                    "runs",
                    json!({"id":"parent","status":"running","ordinal":1,"rootNodeId":"root"}),
                );
            }
            for (task, status) in [("a", a), ("b", b), ("idle", "idle")] {
                p.item(
                    "parent",
                    task,
                    status,
                    json!({
                        "type":"subagent","origin":"app_owned","subagentId":task,
                        "childThreadId":format!("child-{task}"),"prompt":"private fixture input"
                    }),
                )?;
            }
            p.save(db)
        })?;
        let snapshot = ui.call("orchestration.subscribeShell", json!({})).await?["snapshot"].take();
        assert_eq!(snapshot["snapshotSequence"], *changes.borrow_and_update());
        let row = &snapshot["threads"][0];
        assert_eq!(row["id"], thread);
        assert_eq!(row["status"], "running");
        assert_eq!(row.get("runningSubagentCount"), expected.as_ref());
        assert!(
            row.get("pendingBackgroundTasks")
                .is_none_or(|list| list == &json!([]))
        );
        assert!(!row.to_string().contains("private fixture input"));
        assert!(!row.to_string().contains("child-"));
        let detail = ui
            .call(
                "orchestration.getThreadProjection",
                json!({"threadId":thread}),
            )
            .await?;
        assert!(detail["thread"].get("runningSubagentCount").is_none());
    }
    Ok(())
}

#[test]
fn working_badge_deduplicates_native_and_delegated_followups() {
    let mut p = Projection(json!({
        "thread":{"id":"t","activeProviderThreadId":"live"},
        "runs":[{"id":"r","status":"running"}],
        "providerThreads":[
            {"id":"inactive","pendingBackgroundTasks":[{"taskId":"other","kind":"subagent"}]},
            {"id":"live","pendingBackgroundTasks":[
                {"taskId":"native","kind":"subagent"},
                {"taskId":"only","kind":"subagent"},
                {"taskId":"watch","kind":"monitor"},
                {"taskId":"","kind":"subagent"}
            ]}
        ],
        "turnItems":[
            {"id":"native-item","type":"subagent","status":"running",
                "nativeItemRef":{"nativeId":"native"},"childThreadId":"a"},
            {"id":"followup","type":"subagent","status":"waiting","childThreadId":"a"},
            {"id":"unlinked","type":"subagent","status":"pending","childThreadId":null},
            {"id":"app","type":"subagent","status":"running","origin":"app_owned",
                "subagentId":"only","nativeItemRef":{"nativeId":"different"},"childThreadId":"b"},
            {"id":"cmd","type":"command_execution","status":"running"}
        ]
    }));
    assert_eq!(p.summary()["runningSubagentCount"], 3);
    p.0["thread"]["activeProviderThreadId"] = Value::Null;
    assert_eq!(p.summary()["runningSubagentCount"], 4);
}

#[test]
fn working_badge_excludes_rolled_back_runs_and_pending_delivery() {
    let mut p = Projection(json!({
        "thread":{"id":"t","runningSubagentCount":99},
        "providerThreads":[], "subagents":[],
        "runs":[{"id":"past","status":"rolled_back"},{"id":"new","status":"completed"}],
        "turnItems":[
            {"id":"old","type":"subagent","status":"running","runId":"past"},
            {"id":"ready","type":"subagent","status":"waiting","runId":"new","owedDelivery":true},
            {"id":"ended","type":"subagent","status":"failed","runId":"new"}
        ]
    }));
    assert!(p.summary().get("runningSubagentCount").is_none());
    // Clients otherwise treat a pending notification as a live worker.
    p.add("subagents", json!({"id":"delivery","completedAt":null}));
    assert_eq!(p.summary()["runningSubagentCount"], 0);
    p.add(
        "turnItems",
        json!({"id":"active","type":"subagent","status":"running","runId":"new"}),
    );
    assert_eq!(p.summary()["runningSubagentCount"], 1);
    p.add(
        "providerThreads",
        json!({"id":"live","pendingBackgroundTasks":[{"taskId":"only","kind":"subagent"}]}),
    );
    assert_eq!(p.summary()["runningSubagentCount"], 2);
    p.0["runs"][1]["status"] = json!("rolled_back");
    assert_eq!(p.summary()["runningSubagentCount"], 0);
}
