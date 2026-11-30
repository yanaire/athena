use super::*;
use crate::native::{
    open_test_store,
    test_http::{reply, request},
};
use athena_providers::Ollama;
use athena_research::{trial, writing};
use athena_runtime::CancellationToken;
use std::{net::TcpListener, sync::Mutex, time::Duration};

#[tokio::test]
async fn manuscript_stage_events_reopen_with_actual_pinned_actors_outputs_and_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_test_store(dir.path());
    let project = "study";
    store.create_project(project, "Study").unwrap();
    store.ensure_default_team(project).unwrap();
    store
        .create_session(project, "study-chat", "Study chat")
        .unwrap();
    let plan = trial::plan(
        &store,
        project,
        trial::PlanInput {
            goal: "Measure the study".into(),
            units: "mV".into(),
            synthetic: true,
            values: vec![2.0, 4.0],
            expected_mean: 3.0,
            tolerance: 0.0,
            worker: "data-analyst".into(),
            reviewer: "research-verifier".into(),
            model: "fixture".into(),
        },
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let model = Ollama::new(&endpoint).unwrap();
    // Four measurement turns followed by eight manuscript stages, all through the real adapter.
    let wire = std::thread::spawn(move || {
        for _ in 0..12 {
            reply(
                request(&listener, "/api/show").0,
                r#"{"capabilities":["completion","tools"]}"#,
            );
            let (peer, body) = request(&listener, "/api/chat");
            let req: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let last = req["messages"].as_array().unwrap().last().unwrap();
            let prompt = last["content"].as_str().unwrap_or_default();
            let mut msg = json!({"role":"assistant","content":"The mean is 3 [E1]."});
            if req["tools"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty())
                && last["role"] == "user"
            {
                msg["content"] = json!("");
                msg["tool_calls"] = json!([{"function":{"name":"descriptive_stats","arguments":{"values":[2.0,4.0]}}}]);
            } else if prompt.starts_with("Independently review") {
                msg["content"] = json!(
                    r#"{"verdict":"reject","checked":["E1"],"issues":["Revision required."]}"#
                );
            } else if prompt.starts_with("Select the figure") {
                msg["content"] = json!(r#"{"view":"input_order"}"#);
            }
            reply(
                peer,
                &json!({"done":true,"message":msg,"prompt_eval_count":12,"eval_count":6})
                    .to_string(),
            );
        }
    });
    trial::reproduce(
        &store,
        project,
        plan.version,
        &endpoint,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    store
        .journal()
        .begin_run(
            "study-chat",
            "paper-parent",
            "Write and review this measurement",
        )
        .unwrap();
    let streamed = Mutex::new(Vec::new());
    let emit = |event: &athena_core::Event| streamed.lock().unwrap().push(event.clone());
    let parent = Parent {
        store: &store,
        project,
        session: "study-chat",
        run: "paper-parent",
        emit: &emit,
    };
    let pin = Pin::from(&plan);
    let input = || writing::Input {
        project,
        plan_version: plan.version,
        title: "Measured samples",
        model: "fixture",
        planner: "chief",
        writer: "data-analyst",
        reviewer: "research-verifier",
        plotter: Some("paper-explorer"),
        sources: &[],
        timeout: Duration::from_secs(20),
        revise_on_rejection: true,
    };
    let result = writing::orchestrate_observed(
        &store,
        &model,
        input(),
        CancellationToken::new(),
        |_, _| Ok(()),
        &|task, update| record(&parent, &pin, "chief", task, update),
    )
    .await
    .unwrap();
    wire.join().unwrap();
    assert_eq!(result.status, writing::Status::Rejected);
    store.journal().complete("study-chat","paper-parent",&[],&json!({"summary":"Manuscript workflow: rejected.","workflowReceipt":{"editions":[result.receipt,result.latest_draft]}})).unwrap();
    let reopened = open_test_store(dir.path());
    let restored = reopened.journal().replay("study-chat", 0).unwrap();
    let progress = &restored[1..restored.len() - 1];
    assert_eq!(progress, streamed.lock().unwrap().as_slice());
    assert_eq!(progress[0].kind, "workflow.started");
    assert_eq!(progress[0].payload["source"], json!(pin));
    let (pairs, remainder) = progress[1..].as_chunks::<2>();
    assert!(remainder.is_empty());
    let operations = [
        "paper_outline",
        "paper_plot",
        "paper_literature",
        "paper_draft",
        "paper_refine",
        "paper_review",
        "paper_revision",
        "paper_review_revision",
    ];
    assert_eq!(pairs.len(), operations.len());
    for ([started, completed], operation) in pairs.iter().zip(operations) {
        assert_eq!(started.kind, "workflow.task_started");
        assert_eq!(completed.kind, "workflow.task_completed");
        let task = &started.payload;
        let end = &completed.payload;
        let id = |name: &str| task[name].as_str().unwrap();
        assert_eq!(task["operation"], operation);
        for pin in task["inputEditions"].as_array().unwrap() {
            let input: athena_storage::publication::Receipt =
                serde_json::from_value(pin.clone()).unwrap();
            assert_eq!(
                reopened
                    .publication(project, &input.name, input.version)
                    .unwrap()
                    .0,
                input
            );
        }
        if operation == "paper_review_revision" {
            assert!(task["inputEditions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|pin| pin["name"].as_str().unwrap().ends_with("-revision.txt")));
        }
        let actor = reopened
            .bot_run(project, id("sessionId"), id("runId"))
            .unwrap();
        assert_eq!(actor.task_id, id("taskId"));
        assert_eq!(actor.bot_id, id("botId"));
        assert_eq!(task["delegated"], actor.bot_id != "chief");
        assert_eq!(actor.bot_revision, task["botRevision"].as_i64().unwrap());
        assert_eq!(actor.state, "run.completed");
        assert_eq!(task["taskId"], end["taskId"]);
        assert_eq!(
            end["editions"].as_array().unwrap().len(),
            if operation == "paper_plot" { 2 } else { 1 }
        );
        assert!(end["editions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["session"] == task["sessionId"] && e["run"] == task["runId"]));
        if id("operation").starts_with("paper_review") {
            assert_eq!(end["editorialStatus"], "rejected");
        }
    }
    assert_eq!(progress.len(), 17);
    if let Some(path) = std::env::var_os("ATHENA_PAPER_TASK_EVIDENCE") {
        serde_json::to_writer_pretty(std::fs::File::create_new(path).unwrap(), &restored).unwrap();
    }
    store
        .journal()
        .begin_run("study-chat", "cancelled-paper", "Cancel the manuscript")
        .unwrap();
    let interrupted = Parent {
        run: "cancelled-paper",
        emit: &|_| {},
        ..parent
    };
    let stop = CancellationToken::new();
    let partial = writing::orchestrate_observed(
        &store,
        &model,
        input(),
        stop.clone(),
        |_, _| Ok(()),
        &|task, update| {
            let admitted = matches!(update, StageUpdate::Started { .. });
            record(&interrupted, &pin, "chief", task, update)?;
            if admitted {
                stop.cancel();
            }
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(partial.status, writing::Status::Incomplete);
    let aborted = store
        .journal()
        .replay("study-chat", restored.last().unwrap().seq)
        .unwrap();
    assert_eq!(aborted.len(), 4);
    assert_eq!(aborted[2].kind, "workflow.task_started");
    assert_eq!(aborted[3].kind, "workflow.task_cancelled");
    assert_eq!(aborted[2].payload["taskId"], aborted[3].payload["taskId"]);
    assert_eq!(aborted[3].payload["code"], "cancelled");
    assert!(aborted[3].payload.get("editions").is_none());
}
