use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};

use async_trait::async_trait;
use athena_core::{
    EngineError, ModelDelta, ModelRequest, Provider, Role, ToolCall, TurnEnd, Usage,
};
use athena_runtime::{
    team::{run_team, TeamLimits, TeamMember},
    CancellationToken, RunInput,
};
use athena_storage::{BotDraft, BotRole, DesktopStore};
use serde_json::{json, Value};

const PROJECT: &str = "project";
const SESSION: &str = "chief-session";
const RUN: &str = "team-main";

fn usage() -> Usage {
    Usage {
        input_tokens: Some(20),
        output_tokens: Some(10),
    }
}

struct Fixture {
    targets: Vec<&'static str>,
    active: AtomicUsize,
    peak: AtomicUsize,
    child_requests: AtomicUsize,
    cancel_at_two: Option<CancellationToken>,
    fail_member: Option<&'static str>,
    chief_receipt: Mutex<Option<Value>>,
}

struct Active<'a>(&'a AtomicUsize);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Fixture {
    fn new(targets: Vec<&'static str>) -> Self {
        Self {
            targets,
            active: AtomicUsize::default(),
            peak: AtomicUsize::default(),
            child_requests: AtomicUsize::default(),
            cancel_at_two: None,
            fail_member: None,
            chief_receipt: Mutex::default(),
        }
    }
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
        if let Some(tool) = request.tools.first() {
            assert_eq!(tool.name, "delegate_team");
            assert_eq!(request.tools.len(), 1);
            let tasks: Vec<_> = self
                .targets
                .iter()
                .map(|target| {
                    json!({
                        "bot_id":target,"instruction":format!("Return result for {target}")
                    })
                })
                .collect();
            return Ok(TurnEnd {
                tool_calls: vec![ToolCall {
                    id: "team-delegate".into(),
                    name: tool.name.clone(),
                    arguments: json!({"tasks":tasks}),
                }],
                usage: usage(),
            });
        }
        if let Some(result) = request
            .messages
            .iter()
            .rev()
            .find(|msg| msg.role == Role::Tool)
        {
            assert_eq!(result.tool_call_id.as_deref(), Some("team-delegate"));
            assert_eq!(result.tool_name.as_deref(), Some("delegate_team"));
            *self.chief_receipt.lock().unwrap() =
                Some(serde_json::from_str(&result.content).unwrap());
            emit(ModelDelta::Text(
                "Chief synthesized the delivered results.".into(),
            ))?;
            return Ok(TurnEnd {
                tool_calls: vec![],
                usage: usage(),
            });
        }
        assert!(request.tools.is_empty());
        assert_eq!(request.messages.len(), 2);
        let prompt = &request.messages[1].content;
        assert!(!prompt.contains("worker private memory"));
        assert!(!prompt.contains("original chief prompt"));
        self.child_requests.fetch_add(1, Ordering::SeqCst);
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        let _guard = Active(&self.active);
        self.peak.fetch_max(active, Ordering::SeqCst);
        if let Some(cancel) = &self.cancel_at_two {
            if active == 2 {
                cancel.cancel();
            }
            return std::future::pending().await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        emit(ModelDelta::Text(format!(
            "Actual child answer for {}",
            prompt.split_whitespace().last().unwrap()
        )))?;
        let usage = if self
            .fail_member
            .is_some_and(|failed| prompt.contains(failed))
        {
            Usage {
                input_tokens: Some(100_000),
                output_tokens: Some(10),
            }
        } else {
            usage()
        };
        Ok(TurnEnd {
            tool_calls: vec![],
            usage,
        })
    }
}

fn setup() -> (tempfile::TempDir, DesktopStore, Vec<String>) {
    let temp = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&temp.path().join("private/team.sqlite"), None).unwrap();
    store.create_project(PROJECT, "Team").unwrap();
    store.create_session(PROJECT, SESSION, "Chief").unwrap();
    let allowed: Vec<_> = ["alpha", "beta", "gamma"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    for bot in allowed
        .iter()
        .map(String::as_str)
        .chain(std::iter::once("unselected"))
    {
        store
            .create_bot(
                PROJECT,
                bot,
                BotDraft {
                    name: bot,
                    role: BotRole::Worker,
                    instructions: "private profile notes",
                    enabled: true,
                },
            )
            .unwrap();
        store
            .set_bot_memory(PROJECT, bot, "worker private memory")
            .unwrap();
    }
    (temp, store, allowed)
}

fn input() -> RunInput<'static> {
    RunInput {
        session: SESSION,
        run: RUN,
        model: "fixture",
        prompt: "original chief prompt",
    }
}

fn members(bots: &[String]) -> Vec<TeamMember<'_>> {
    bots.iter()
        .map(|bot_id| TeamMember {
            bot_id,
            revision: Some(1),
        })
        .collect()
}

fn limits<'a>(members: &'a [TeamMember<'a>]) -> TeamLimits<'a> {
    TeamLimits {
        members,
        max_tokens: 4096,
        timeout: Duration::from_secs(5),
    }
}

#[tokio::test]
async fn concurrent_wave_returns_exact_results_to_chief_and_preserves_selected_session() {
    let (_temp, store, bots) = setup();
    let mut provider = Fixture::new(vec!["alpha", "beta", "gamma"]);
    provider.fail_member = Some("beta");
    let mut live = Vec::new();
    run_team(
        &store,
        PROJECT,
        &provider,
        input(),
        &limits(&members(&bots)),
        CancellationToken::new(),
        |event| live.push(event.clone()),
    )
    .await
    .unwrap();
    assert_eq!(provider.peak.load(Ordering::SeqCst), 2);
    assert_eq!(provider.child_requests.load(Ordering::SeqCst), 3);
    assert_eq!(
        store.selection().unwrap().selected_session_id.as_deref(),
        Some(SESSION)
    );
    let delegated = live
        .iter()
        .find(|event| event.kind == "tool.started" && event.payload["name"] == "delegate_team")
        .unwrap();
    assert_eq!(delegated.bot_id, "chief");
    assert_eq!(delegated.payload["team"]["max_parallel"], 2);
    assert_eq!(delegated.payload["team"]["depth"], 1);
    let result = provider.chief_receipt.lock().unwrap().clone().unwrap();
    let children = result["children"].as_array().unwrap();
    assert_eq!(children.len(), 3);
    for (index, child) in children.iter().enumerate() {
        let receipt = store
            .bot_run(
                PROJECT,
                child["session_id"].as_str().unwrap(),
                child["run_id"].as_str().unwrap(),
            )
            .unwrap();
        assert_eq!(child["bot_id"], receipt.bot_id);
        assert_eq!(child["task_id"], receipt.task_id);
        assert_eq!(child["state"], receipt.state);
        assert_eq!(
            delegated.payload["team"]["children"][index]["run_id"],
            child["run_id"]
        );
        if index == 1 {
            assert_eq!(child["result"], json!({"code":"token_limit"}));
        } else {
            let messages = store
                .bot_run_messages(PROJECT, &receipt.session, &receipt.run_id)
                .unwrap();
            assert_eq!(child["result"]["text"], messages.last().unwrap().content);
        }
    }
    let checkpoint = store.journal().history(SESSION).unwrap();
    assert_eq!(
        checkpoint.last().unwrap().content,
        "Chief synthesized the delivered results."
    );
    assert_eq!(
        serde_json::from_str::<Value>(&checkpoint[checkpoint.len() - 2].content).unwrap(),
        result
    );
    assert_eq!(store.journal().replay(SESSION, 0).unwrap(), live);
}

#[tokio::test]
async fn an_unselected_or_duplicate_target_creates_no_child_session() {
    for targets in [vec!["alpha", "unselected"], vec!["alpha", "alpha"]] {
        let (_temp, store, bots) = setup();
        let provider = Fixture::new(targets);
        let outcome = run_team(
            &store,
            PROJECT,
            &provider,
            input(),
            &limits(&members(&bots)),
            CancellationToken::new(),
            |_| {},
        )
        .await;
        assert_eq!(outcome.unwrap_err().code, "invalid_team");
        assert_eq!(provider.child_requests.load(Ordering::SeqCst), 0);
        assert!(store
            .require_session(PROJECT, "team-main-child-1-session")
            .is_err());
        assert!(!store
            .journal()
            .replay(SESSION, 0)
            .unwrap()
            .iter()
            .any(|event| event.kind == "tool.started" && event.payload["name"] == "delegate_team"));
    }
}

#[tokio::test]
async fn cancelling_chief_cancels_active_children_before_starting_a_queued_child() {
    let (_temp, store, bots) = setup();
    let cancel = CancellationToken::new();
    let mut provider = Fixture::new(vec!["alpha", "beta", "gamma"]);
    provider.cancel_at_two = Some(cancel.clone());
    let outcome = run_team(
        &store,
        PROJECT,
        &provider,
        input(),
        &limits(&members(&bots)),
        cancel,
        |_| {},
    )
    .await;
    assert_eq!(outcome.unwrap_err().code, "cancelled");
    assert!(store
        .require_session(PROJECT, "team-main-child-3-session")
        .is_err());
    let parent = store.journal().replay(SESSION, 0).unwrap();
    assert_eq!(parent.last().unwrap().kind, "run.cancelled");
    let children = parent
        .iter()
        .find(|event| event.kind == "tool.started" && event.payload["name"] == "delegate_team")
        .unwrap()
        .payload["team"]["children"]
        .as_array()
        .unwrap();
    for child in &children[..2] {
        let receipt = store
            .bot_run(
                PROJECT,
                child["session_id"].as_str().unwrap(),
                child["run_id"].as_str().unwrap(),
            )
            .unwrap();
        assert_eq!(receipt.state, "run.cancelled");
    }
    assert_eq!(provider.active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_stale_member_revision_is_rejected_before_admission() {
    let (_temp, store, bots) = setup();
    let provider = Fixture::new(vec!["alpha"]);
    let mut selected = members(&bots);
    selected[0].revision = Some(2);
    let error = run_team(
        &store,
        PROJECT,
        &provider,
        input(),
        &limits(&selected),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "bot_revision_changed");
    assert!(store.journal().replay(SESSION, 0).unwrap().is_empty());
    assert_eq!(provider.child_requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_selected_bot_can_answer_or_delegate_under_its_own_identity() {
    use athena_runtime::team::{run_actor_team, TeamRoute};
    use athena_storage::BotDispatch;

    let (_temp, store, bots) = setup();
    let members = members(&bots[1..]);
    let draft = BotDraft {
        name: "Beta",
        role: BotRole::Worker,
        instructions: "",
        enabled: true,
    };
    store
        .revise_bot_with_model(PROJECT, "beta", 1, draft, Some(("worker-model", false)))
        .unwrap();
    let mut members = members;
    members[0].revision = Some(2);
    for (id, delegate) in [("plain", false), ("delegated", true)] {
        let task = format!("{id}-lead");
        store
            .dispatch_bot_revision(
                BotDispatch {
                    project: PROJECT,
                    session: SESSION,
                    bot: "alpha",
                    task: &task,
                    body: "Please answer",
                    source_run: None,
                },
                Some(1),
            )
            .unwrap();
        let provider = SelectivelyDelegate {
            delegate,
            models: Mutex::new(Vec::new()),
        };
        let input = RunInput {
            session: SESSION,
            run: id,
            model: "lead-model",
            prompt: "Please answer",
        };
        run_actor_team(
            &store,
            TeamRoute {
                project: PROJECT,
                lead_task: Some(&task),
            },
            &provider,
            input,
            &limits(&members),
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        let models = provider.models.lock().unwrap();
        assert_eq!(
            *models,
            if delegate {
                vec!["lead-model", "worker-model", "lead-model"]
            } else {
                vec!["lead-model"]
            }
        );
        assert_eq!(store.bot_run(PROJECT, SESSION, id).unwrap().bot_id, "alpha");
        assert_eq!(
            store
                .journal()
                .replay(SESSION, 0)
                .unwrap()
                .iter()
                .filter(|e| e.run_id == id && e.kind == "tool.started")
                .count(),
            usize::from(delegate)
        );
    }
}

struct SelectivelyDelegate {
    delegate: bool,
    models: Mutex<Vec<String>>,
}

#[async_trait]
impl Provider for SelectivelyDelegate {
    fn id(&self) -> &str {
        "fixture"
    }
    async fn stream(
        &self,
        req: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.models.lock().unwrap().push(req.model.clone());
        if self.delegate && !req.tools.is_empty() {
            assert!(req.messages[0].content.contains("alpha"));
            Ok(TurnEnd {
                usage: usage(),
                tool_calls: vec![ToolCall {
                    id: "one".into(),
                    name: "delegate_team".into(),
                    arguments: json!({"tasks":[{"bot_id":"beta","instruction":"Compute the requested result."}]}),
                }],
            })
        } else {
            emit(ModelDelta::Text("Done.".into()))?;
            Ok(TurnEnd {
                usage: usage(),
                tool_calls: vec![],
            })
        }
    }
}
