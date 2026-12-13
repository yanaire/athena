use super::*;
use crate::{Options, Workspace};

#[tokio::test]
async fn cancellation_preserves_completed_steps_and_optional_reasons() -> Result<()> {
    // Never load or write definitions from a developer's workflow directory.
    if std::env::var_os("T3CODE_WORKFLOWS").is_some() {
        let result = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "workflow::cancel_tests::cancellation_preserves_completed_steps_and_optional_reasons",
                "--nocapture",
            ])
            .env_remove("T3CODE_WORKFLOWS")
            .output()?;
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && output.contains("1 passed"),
            "{output} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    std::fs::create_dir(&root)?;
    let open = || {
        crate::server::open_control(
            Options::new(root.clone(), dir.path().join("profile")),
            String::new(),
            &crate::auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };

    // No background worker: the timer is due but can advance only on the next tick.
    let ui = open()?;
    ui.call(
        "server.updateSettings",
        json!({"patch":{"workflowsEnabled":true}}),
    )
    .await?;
    let source = r#"
        const {workflow, step, sleep, invoke, store} = T3;
        const two = workflow("two", {
          version: 1, payload: Schema.Null, returns: Schema.String,
          onEnd: (_, end) => store.entry("end/" + end.id, Schema.String)
            .set(end.outcome + ":" + String(end.reason)),
        }, Effect.fn(function* () {
          const first = yield* step("first", {returns: Schema.String}, Effect.succeed("saved"));
          yield* sleep("hold", "0 millis");
          return yield* step("second", {returns: Schema.String}, Effect.succeed(first + " then second"));
        }));
        workflow("parent", {version: 1, payload: Schema.Null, returns: Schema.String},
          Effect.fn(function* () {
            const end = yield* invoke("child", two, null);
            return end.outcome + ":" + end.reason.trim();
          }));
    "#;
    let defs = ui
        .call(
            "workflows.saveDefinition",
            json!({"name":"two.ts","source":source}),
        )
        .await?;
    assert_eq!(defs["problems"], json!([]), "{defs}");
    // Stop a parent (cascading to its child), or let the parent observe just
    // the child stopping. A literal "cancelled" is still a supplied explanation.
    let mut cases = vec![];
    for (stop_parent, reason) in [
        (true, None),
        (true, Some("cancelled")),
        (false, Some("requested stop")),
        (false, None),
    ] {
        let parent = ui
            .call(
                "workflows.start",
                json!({"workflow":"parent","payload":null}),
            )
            .await?;
        // One tick to invoke, one to create the child, one to reach its timer.
        for _ in 0..3 {
            ui.0.tick_workflows()?;
        }
        let family = ui.call("workflows.get", parent.clone()).await?;
        let child = json!({"runId":family["children"][0]["runId"]});
        let before = ui.call("workflows.get", child.clone()).await?;
        assert_eq!(before["run"]["status"], "waiting", "{before}");
        assert_eq!(before["steps"][0]["result"], "saved");
        assert_eq!(before["steps"][1]["kind"], "sleep");
        let mut request = if stop_parent {
            parent.clone()
        } else {
            child.clone()
        };
        if let Some(text) = reason {
            request["reason"] = json!(text);
        }
        ui.call("workflows.cancel", request).await?;
        cases.push((
            parent,
            child,
            stop_parent,
            reason,
            before["steps"][0].clone(),
        ));
    }
    // A live run with the same definition must still advance across the restart.
    let active = ui
        .call("workflows.start", json!({"workflow":"two","payload":null}))
        .await?;
    ui.0.tick_workflows()?;
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    let reopened = crate::test_support::reopen_workspace(former, open).await?;
    reopened.0.tick_workflows()?;
    reopened.0.tick_workflows()?;
    let done = reopened.call("workflows.get", active).await?;
    assert_eq!(done["run"]["status"], "completed", "{done}");
    assert_eq!(done["run"]["result"], "saved then second");
    assert_eq!(done["steps"][3]["name"], "onEnd");
    let subscribed = reopened.call("workflows.subscribe", json!({})).await?;
    let receipts = reopened.call("workflows.storeList", json!({})).await?;
    for (parent, child, stop_parent, reason, first) in cases {
        let key = format!("end/{}", required(&child, "runId")?);
        let doc = reopened.call("workflows.get", child).await?;
        assert_eq!(doc["run"]["status"], "cancelled");
        assert!(doc["run"]["endedAt"].is_string());
        assert_eq!(doc["run"]["resumesAt"], Value::Null);
        assert_eq!(doc["steps"].as_array().unwrap().len(), 3);
        let end = &doc["steps"][2];
        assert_eq!(end["name"], "onEnd");
        assert_eq!(end["kind"], "step");
        assert_eq!(end["status"], "completed");
        assert_eq!(end["attempts"], 1);
        assert!(end["startedAt"].is_string() && end["endedAt"].is_string());
        assert_eq!(end["result"], Value::Null);
        let summary = list(&subscribed, "runs")
            .iter()
            .find(|r| r["runId"] == doc["run"]["runId"])
            .unwrap();
        assert_eq!(
            summary["progress"],
            json!({
                 "done":2,"failed":1,"step":{"name":"onEnd","kind":"step","status":"completed","startedAt":end["startedAt"]}
            })
        );
        let raw = reopened
            .0
            .database
            .record(RUNS, required(&doc["run"], "runId")?)?
            .unwrap();
        assert_eq!(list(&raw, "steps"), &list(&doc, "steps")[..2]);
        assert_eq!(raw["endReceipt"]["startedAt"], end["startedAt"]);
        assert_eq!(raw["endReceipt"]["endedAt"], end["endedAt"]);
        assert_eq!(doc["steps"][1]["name"], "hold");
        assert_eq!(doc["steps"][0], first);
        assert_eq!(doc["steps"][1]["status"], "failed");
        assert_eq!(doc["steps"][1]["detail"], "cancelled");
        assert_eq!(doc["run"].get("detail"), Some(&json!(reason)));
        let family = reopened.call("workflows.get", parent).await?;
        assert!(
            !list(&family, "steps")
                .iter()
                .any(|row| row["name"] == "onEnd")
        );
        if stop_parent {
            assert_eq!(family["run"]["status"], "cancelled");
            assert_eq!(family["run"]["detail"], json!(reason));
        } else {
            assert_eq!(family["run"]["status"], "completed", "{family}");
            assert_eq!(
                family["run"]["result"],
                format!("cancelled:{}", reason.unwrap_or(""))
            );
        }
        // An onEnd callback is cleanup, not the deferred second business step.
        assert_eq!(
            receipts[key],
            format!("cancelled:{}", reason.unwrap_or("undefined"))
        );
    }
    Ok(())
}
