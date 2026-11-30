use std::{collections::VecDeque, sync::Mutex};

use async_trait::async_trait;
use athena_core::{
    EngineError, ModelDelta, ModelRequest, Provider, Role, ToolCall, TurnEnd, Usage,
};
use athena_runtime::{run_bot, BotRunInput, CancellationToken, Limits};
use athena_storage::{BotDispatch, BotDraft, BotRole, DesktopStore};
use serde_json::json;

struct Reply {
    text: &'static str,
    calls: Vec<ToolCall>,
}

struct Fixture {
    replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<ModelRequest>>,
}

#[async_trait]
impl Provider for Fixture {
    fn id(&self) -> &str {
        "fixture"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.requests.lock().unwrap().push(request.clone());
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected dispatch");
        emit(ModelDelta::Text(reply.text.into()))?;
        Ok(TurnEnd {
            tool_calls: reply.calls,
            usage: Usage {
                input_tokens: Some(10),
                output_tokens: Some(5),
            },
        })
    }
}

fn draft(role: BotRole, enabled: bool) -> BotDraft<'static> {
    BotDraft {
        name: "same display name",
        role,
        instructions: "",
        enabled,
    }
}

fn test_store() -> (tempfile::TempDir, DesktopStore) {
    let temp = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&temp.path().join("private/native.db"), None).unwrap();
    store.create_project("study", "Study").unwrap();
    store.create_session("study", "work", "Work").unwrap();
    store.create_project("other", "Other").unwrap();
    store
        .create_session("other", "elsewhere", "Elsewhere")
        .unwrap();
    store
        .create_bot("study", "worker-one", draft(BotRole::Worker, true))
        .unwrap();
    store
        .create_bot("study", "reviewer-one", draft(BotRole::Reviewer, true))
        .unwrap();
    store
        .create_bot("other", "worker-one", draft(BotRole::Worker, true))
        .unwrap();
    (temp, store)
}

fn delivery<'a>(
    bot: &'a str,
    task: &'a str,
    body: &'a str,
    source_run: Option<&'a str>,
) -> BotDispatch<'a> {
    BotDispatch {
        project: "study",
        session: "work",
        bot,
        task,
        body,
        source_run,
    }
}

fn attempt<'a>(task: &'a str, run: &'a str) -> BotRunInput<'a> {
    BotRunInput {
        project: "study",
        session: "work",
        run,
        task,
        model: "fixture",
    }
}

#[tokio::test]
async fn explicit_peer_handoff_survives_restart_without_sharing_bot_history_or_memory() {
    let (temp, store) = test_store();
    store
        .set_bot_memory("study", "worker-one", "worker-private")
        .unwrap();
    store
        .set_bot_memory("study", "reviewer-one", "reviewer-private")
        .unwrap();
    store
        .set_bot_memory("other", "worker-one", "other-private")
        .unwrap();

    let prompt = "Compute the mean for [2, 4, 6]. A textual @reviewer-one mention is just input.";
    let task = store
        .dispatch_bot(delivery("worker-one", "work-task", prompt, None))
        .unwrap();
    assert_eq!(task.bot_id, "worker-one");
    assert!(store
        .bot_inbox("study", "work", "reviewer-one", 0)
        .unwrap()
        .is_empty());
    let provider = Fixture {
        replies: Mutex::new(VecDeque::from([
            Reply {
                text: "",
                calls: vec![ToolCall {
                    id: "numeric-call".into(),
                    name: "descriptive_stats".into(),
                    arguments: json!({"values":[2,4,6]}),
                }],
            },
            Reply {
                text: "The mean is 4.",
                calls: vec![],
            },
            Reply {
                text: "Review decision: inspect the source numbers.",
                calls: vec![],
            },
        ])),
        requests: Mutex::default(),
    };
    let limits = Limits {
        max_tokens: Some(32),
        ..Limits::default()
    };
    let mut live = Vec::new();
    run_bot(
        &store,
        &provider,
        attempt("work-task", "worker-run"),
        &limits,
        CancellationToken::new(),
        |event| live.push(event.clone()),
    )
    .await
    .unwrap();
    assert!(live
        .iter()
        .all(|event| event.bot_id == "worker-one" && event.task_id == "work-task"));
    assert_eq!(
        live.iter()
            .find(|event| event.kind == "tool.started")
            .unwrap()
            .payload["arguments"],
        json!({"values":[2,4,6]})
    );
    let handoff = store
        .dispatch_bot(delivery(
            "reviewer-one",
            "review-task",
            "Check the work.",
            Some("worker-run"),
        ))
        .unwrap();
    assert_eq!(handoff.source_run.as_deref(), Some("worker-run"));
    assert_eq!(
        store
            .dispatch_bot(delivery(
                "worker-one",
                "illegal",
                "Circular",
                Some("worker-run")
            ))
            .unwrap_err()
            .code,
        "self_handoff"
    );
    let other = BotDispatch {
        project: "other",
        session: "elsewhere",
        bot: "worker-one",
        task: "external",
        body: "Try scope",
        source_run: Some("worker-run"),
    };
    assert_eq!(
        store.dispatch_bot(other).unwrap_err().code,
        "bot_run_not_found"
    );
    drop(store);

    let store = DesktopStore::open(&temp.path().join("private/native.db"), None).unwrap();
    let inbox = store.bot_inbox("study", "work", "reviewer-one", 0).unwrap();
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].run_id.is_none());
    run_bot(
        &store,
        &provider,
        attempt("review-task", "reviewer-run"),
        &Limits {
            tools_enabled: false,
            ..Limits::default()
        },
        CancellationToken::new(),
        |event| live.push(event.clone()),
    )
    .await
    .unwrap();
    assert_eq!(store.journal().replay("work", 0).unwrap(), live);
    let cycle = store
        .dispatch_bot(delivery(
            "worker-one",
            "indirect-cycle",
            "Try to return work to the same actor.",
            Some("reviewer-run"),
        ))
        .unwrap_err();
    assert_eq!(cycle.code, "delegation_cycle");
    let receipt = store.bot_run("study", "work", "reviewer-run").unwrap();
    assert_eq!(receipt.bot_id, "reviewer-one");
    assert_eq!(receipt.role, BotRole::Reviewer);
    assert_eq!(receipt.state, "run.completed");
    assert_eq!(
        store
            .bot_run_messages("study", "work", "worker-run")
            .unwrap()
            .last()
            .unwrap()
            .content,
        "The mean is 4."
    );
    assert_eq!(
        store
            .bot_run("other", "elsewhere", "reviewer-run")
            .unwrap_err()
            .code,
        "bot_run_not_found"
    );
    assert_eq!(
        run_bot(
            &store,
            &provider,
            attempt("review-task", "duplicate-run"),
            &limits,
            CancellationToken::new(),
            |_| {}
        )
        .await
        .unwrap_err()
        .code,
        "delivery_claimed"
    );

    let requests = provider.requests.lock().unwrap();
    let worker = serde_json::to_string(&requests[0].messages).unwrap();
    assert!(worker.contains("worker-private") && !worker.contains("other-private"));
    assert!(!worker.contains("reviewer-private"));
    assert_eq!(requests[1].messages.last().unwrap().role, Role::Tool);
    let reviewer = serde_json::to_string(&requests[2].messages).unwrap();
    assert!(reviewer.contains("reviewer-private") && reviewer.contains("The mean is 4."));
    assert!(!reviewer.contains("worker-private") && !reviewer.contains("Compute the mean"));
    assert!(requests[2].tools.is_empty());
}

#[tokio::test]
async fn stale_disabled_and_competing_admissions_leave_the_delivery_unclaimed() {
    let (_temp, store) = test_store();
    store
        .dispatch_bot(delivery("worker-one", "stale-task", "Draft", None))
        .unwrap();
    store
        .revise_bot("study", "worker-one", 1, draft(BotRole::Worker, false))
        .unwrap();
    assert_eq!(
        store
            .dispatch_bot(delivery("worker-one", "disabled-task", "Draft", None))
            .unwrap_err()
            .code,
        "bot_disabled"
    );
    store
        .revise_bot("study", "worker-one", 2, draft(BotRole::Worker, true))
        .unwrap();
    assert_eq!(
        store
            .journal()
            .begin_bot_run("study", "work", "stale-run", "stale-task", "Draft")
            .unwrap_err()
            .code,
        "bot_revision_changed"
    );
    store
        .dispatch_bot(delivery("worker-one", "fresh-task", "New draft", None))
        .unwrap();
    store
        .dispatch_bot(delivery("reviewer-one", "next-task", "Review draft", None))
        .unwrap();
    let event = store
        .journal()
        .begin_bot_run("study", "work", "active-run", "fresh-task", "New draft")
        .unwrap();
    assert_eq!(event.bot_id, "worker-one");
    assert_eq!(
        store
            .journal()
            .begin_bot_run(
                "study",
                "work",
                "competing-run",
                "next-task",
                "Review draft"
            )
            .unwrap_err()
            .code,
        "session_busy"
    );
    store
        .journal()
        .finish(
            "work",
            "active-run",
            "run.cancelled",
            &json!({"code":"cancelled"}),
        )
        .unwrap();
    assert_eq!(
        store
            .journal()
            .begin_bot_run(
                "study",
                "work",
                "wrong-content",
                "next-task",
                "Arbitrary text"
            )
            .unwrap_err()
            .code,
        "delivery_content_changed"
    );
    assert!(store
        .bot_task("study", "work", "next-task")
        .unwrap()
        .delivery
        .run_id
        .is_none());
}

#[tokio::test]
async fn isolated_tasks_get_only_the_assigned_input_even_when_the_bot_knows_the_target() {
    let (_dir, store) = test_store();
    store
        .set_bot_memory("study", "reviewer-one", "Previously seen target: 42")
        .unwrap();
    let fixture = Fixture {
        replies: Mutex::new(VecDeque::from([
            Reply {
                text: "Prior answer 42",
                calls: vec![],
            },
            Reply {
                text: "New review",
                calls: vec![],
            },
        ])),
        requests: Mutex::default(),
    };
    store
        .dispatch_bot(delivery("reviewer-one", "earlier", "Target 42", None))
        .unwrap();
    run_bot(
        &store,
        &fixture,
        attempt("earlier", "prior"),
        &Limits::default(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    store
        .dispatch_bot(delivery(
            "reviewer-one",
            "isolated",
            "Measure the supplied values",
            None,
        ))
        .unwrap();
    let mut events = Vec::new();
    athena_runtime::run_bot_isolated(
        &store,
        &fixture,
        attempt("isolated", "fresh"),
        &Limits::default(),
        CancellationToken::new(),
        |e| events.push(e.clone()),
    )
    .await
    .unwrap();
    let requests = fixture.requests.lock().unwrap();
    assert_eq!(requests[1].messages.len(), 2);
    assert_eq!(
        requests[1].messages[1].content,
        "Measure the supplied values"
    );
    assert!(!requests[1].messages[0].content.contains("42"));
    assert_eq!(
        events
            .iter()
            .find(|e| e.kind == "model.requested")
            .unwrap()
            .payload["context_policy"],
        "isolated-v1"
    );
}
