use async_trait::async_trait;
use athena_core::{
    EngineError, ModelDelta, ModelRequest, Provider, Role, ToolCall, TurnEnd, Usage,
};
use athena_runtime::{run, CancellationToken, Limits, RunInput};
use athena_storage::Store;
use serde_json::{json, Value};
use std::{collections::VecDeque, sync::Mutex, time::Duration};

enum Reply {
    Turn(Vec<&'static str>, Vec<ToolCall>),
    Wait,
}

struct Script {
    replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl Script {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl Provider for Script {
    fn id(&self) -> &str {
        "test"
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
            .expect("unexpected model call");
        let (text, tool_calls) = match reply {
            Reply::Turn(text, calls) => (text, calls),
            Reply::Wait => {
                emit(ModelDelta::Text("partial".into()))?;
                return std::future::pending().await;
            }
        };
        for fragment in text {
            emit(ModelDelta::Text(fragment.into()))?;
        }
        Ok(TurnEnd {
            tool_calls,
            usage: Usage {
                input_tokens: Some(10),
                output_tokens: Some(5),
            },
        })
    }
}

fn stats(arguments: Value) -> ToolCall {
    ToolCall {
        id: "call-1".into(),
        name: "descriptive_stats".into(),
        arguments,
    }
}

fn input(run: &str) -> RunInput<'_> {
    RunInput {
        session: "session-one",
        run,
        model: "fixture",
        prompt: "Find summary statistics for 2, 4 and 6.",
    }
}

fn db(temp: &tempfile::TempDir) -> Store {
    Store::open(&temp.path().join("private/native.db")).unwrap()
}

#[tokio::test]
async fn model_selected_tool_results_and_conversation_survive_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let store = db(&temp);
    let provider = Script::new([
        Reply::Turn(vec![], vec![stats(json!({"values":[2,4,6]}))]),
        Reply::Turn(vec!["The mean ", "is 4."], vec![]),
    ]);
    let mut events = Vec::new();
    run(
        &store,
        &provider,
        input("first"),
        &Limits::default(),
        CancellationToken::new(),
        |event| events.push(event.clone()),
    )
    .await
    .unwrap();
    {
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests[0].tools[0].name, "descriptive_stats");
        let result = requests[1].messages.last().unwrap();
        assert_eq!(result.role, Role::Tool);
        assert_eq!(result.tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(
            serde_json::from_str::<Value>(&result.content).unwrap(),
            json!({"min":2.0,"max":6.0,"mean":4.0,"count":3})
        );
    }
    drop(store);

    let reopened = db(&temp);
    assert_eq!(events, reopened.replay("session-one", 0).unwrap());
    assert_eq!(events.last().unwrap().kind, "run.completed");
    let resumed = Script::new([Reply::Turn(vec!["I remember."], vec![])]);
    run(
        &reopened,
        &resumed,
        RunInput {
            prompt: "What was the mean?",
            ..input("second")
        },
        &Limits::default(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    let requests = resumed.requests.lock().unwrap();
    let prior = &requests[0].messages[requests[0].messages.len() - 2];
    assert_eq!(prior.role, Role::Assistant);
    assert_eq!(prior.content, "The mean is 4.");
}

#[tokio::test]
async fn cancellation_drops_a_stalled_model_and_records_a_terminal_event() {
    let temp = tempfile::tempdir().unwrap();
    let store = db(&temp);
    let provider = Script::new([Reply::Wait]);
    let cancel = CancellationToken::new();
    let result = run(
        &store,
        &provider,
        input("cancel"),
        &Limits::default(),
        cancel.clone(),
        |event| {
            if event.kind == "model.text_delta" {
                cancel.cancel();
            }
        },
    )
    .await;
    assert_eq!(result.unwrap_err().code, "cancelled");
    assert_eq!(
        store.replay("session-one", 0).unwrap().last().unwrap().kind,
        "run.cancelled"
    );
    assert!(store.history("session-one").unwrap().is_empty());
}

#[tokio::test]
async fn deadline_closes_a_stalled_model_request() {
    let temp = tempfile::tempdir().unwrap();
    let store = db(&temp);
    let provider = Script::new([Reply::Wait]);
    let limits = Limits {
        timeout: Duration::from_millis(100),
        ..Limits::default()
    };
    let error = run(
        &store,
        &provider,
        input("timeout"),
        &limits,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "timeout");
    let events = store.replay("session-one", 0).unwrap();
    assert_eq!(events.last().unwrap().payload["code"], "timeout");
}

#[tokio::test]
async fn invalid_calls_and_budget_exhaustion_do_not_trigger_another_model_request() {
    let valid = stats(json!({"values":[42]}));
    let cases = [
        (
            Reply::Turn(
                vec![],
                vec![ToolCall {
                    name: "read_file".into(),
                    ..valid.clone()
                }],
            ),
            Limits::default(),
            "tool_denied",
        ),
        (
            Reply::Turn(vec![], vec![valid.clone()]),
            Limits {
                tools_enabled: false,
                ..Limits::default()
            },
            "tool_denied",
        ),
        (
            Reply::Turn(vec![], vec![valid.clone(), valid.clone()]),
            Limits::default(),
            "invalid_call",
        ),
        (
            Reply::Turn(vec![], vec![stats(json!({"values":[1],"path":"outside"}))]),
            Limits::default(),
            "invalid_arguments",
        ),
        (
            Reply::Turn(vec![], vec![valid.clone()]),
            Limits {
                max_rounds: 1,
                ..Limits::default()
            },
            "round_limit",
        ),
        (
            Reply::Turn(vec!["too much"], vec![]),
            Limits {
                max_output_bytes: 3,
                ..Limits::default()
            },
            "output_limit",
        ),
        (
            Reply::Turn(vec![], vec![valid]),
            Limits {
                max_tokens: Some(15),
                ..Limits::default()
            },
            "token_limit",
        ),
        (
            Reply::Turn(vec!["done"], vec![]),
            Limits {
                max_tokens: Some(10),
                ..Limits::default()
            },
            "token_limit",
        ),
    ];
    for (reply, limits, code) in cases {
        let temp = tempfile::tempdir().unwrap();
        let store = db(&temp);
        let provider = Script::new([reply]);
        let error = run(
            &store,
            &provider,
            input("limits"),
            &limits,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, code);
        let events = store.replay("session-one", 0).unwrap();
        assert_eq!(events.last().unwrap().kind, "run.failed");
        if code == "tool_denied" {
            assert!(!events.iter().any(|event| event.kind.starts_with("tool.")));
        }
        if !limits.tools_enabled {
            assert!(provider.requests.lock().unwrap()[0].tools.is_empty());
        }
    }
}

#[tokio::test]
async fn active_runs_are_isolated_and_dropping_the_future_releases_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let store = db(&temp);
    let stalled = Script::new([Reply::Wait]);
    let other = Script::new([Reply::Turn(vec!["Independent."], vec![])]);
    let limits = Limits::default();
    let (signal, mut started) = tokio::sync::oneshot::channel();
    let mut signal = Some(signal);
    let mut first = Box::pin(run(
        &store,
        &stalled,
        input("held"),
        &limits,
        CancellationToken::new(),
        |event| {
            if event.kind == "model.text_delta" {
                signal.take().unwrap().send(()).unwrap();
            }
        },
    ));
    tokio::select! {
        _ = &mut started => {},
        _ = &mut first => panic!("expected a pending provider")
    }
    let collision = run(
        &store,
        &other,
        input("collision"),
        &limits,
        CancellationToken::new(),
        |_| {},
    )
    .await;
    assert_eq!(collision.unwrap_err().code, "session_busy");
    run(
        &store,
        &other,
        RunInput {
            session: "independent",
            ..input("other")
        },
        &limits,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    drop(first);
    assert_eq!(
        store.replay("session-one", 0).unwrap().last().unwrap().kind,
        "run.cancelled"
    );
    assert_eq!(
        store.replay("independent", 0).unwrap().last().unwrap().kind,
        "run.completed"
    );
}
