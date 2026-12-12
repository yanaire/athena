//! Real queue, provider callback and RPC subscription. No model or network.
use super::*;
use crate::{Options, Workspace, auth, rpc, server};
use time::{Duration, OffsetDateTime};

struct Fixture {
    ui: Workspace,
    thread: String,
    _root: tempfile::TempDir,
}

fn session(permissions: &[&str]) -> Result<auth::Session> {
    let now = OffsetDateTime::now_utc();
    Ok(serde_json::from_value(json!({
        "id":id(), "method":"browser-session-cookie", "subject":"fixture",
        "permissions":permissions, "issued":now, "expires":now+Duration::hours(1),
        "client":{}
    }))?)
}

impl Fixture {
    async fn open() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        std::fs::create_dir(&project)?;
        let host = server::open_control(
            Options::new(project, root.path().join("profile")),
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )?;
        let thread = required(&host.database.initial, "bootstrapThreadId")?.to_owned();
        let ui = Workspace(host);
        ui.call(
            "server.updateSettings",
            json!({"patch":{"promptSuggestionsEnabled":true}}),
        )
        .await?;
        Ok(Self {
            ui,
            thread,
            _root: root,
        })
    }

    fn enqueue(&self, mode: &str) -> Result<String> {
        self.ui.0.command(
            "orchestration.dispatchCommand",
            &json!({
                "threadId":self.thread, "commandId":id(), "messageId":id(),
                "type":"message.dispatch", "text":"Review", "attachments":[],
                "dispatchMode":{"type":mode}
            }),
        )?;
        let p = self.ui.0.database.detail(&self.thread)?;
        let last = p["projection"]["runs"].as_array().unwrap().last().unwrap();
        Ok(required(last, "id")?.to_owned())
    }

    fn start(&self) -> Result<Turn> {
        let run = self.enqueue("start_immediately")?;
        self.ui.0.claim(&self.thread, &run)?.context("claimed")
    }

    fn cancel(&self, run: &str) -> Result<()> {
        self.ui.0.command(
            "orchestration.dispatchCommand",
            &json!({
                "threadId":self.thread, "commandId":id(), "type":"queued-run.cancel", "runId":run
            }),
        )?;
        Ok(())
    }

    async fn first(&self, session: &auth::Session) -> Result<Value> {
        rpc::first_test_chunk(
            self.ui.0.clone(),
            session,
            "orchestration.subscribePromptSuggestion",
            json!({"threadId":self.thread}),
        )
        .await
    }
    async fn offer(&self) -> Result<Value> {
        self.first(&session(&["orchestration:read"])?).await
    }
}

#[tokio::test]
async fn queue_cancellation_allows_sampling_but_hides_live_turn_predictions() -> Result<()> {
    let f = Fixture::open().await?;
    let turn = f.start()?;
    let queued = f.enqueue("queue_after_active")?;
    assert!(!turn.suggestions_enabled());
    f.cancel(&queued)?;
    assert!(turn.suggestions_enabled());
    turn.suggest("다음 단계도 진행해 줘");
    assert_eq!(f.offer().await?, Value::Null);
    f.ui.0
        .finish_turn(&f.thread, &turn.run, "completed", None)?;
    let expected = json!({"runId":turn.run,"text":"다음 단계도 진행해 줘"});
    assert_eq!(f.offer().await?, expected);
    assert_eq!(
        f.ui.prompt_suggestion(&f.thread, &turn.run).as_deref(),
        Some("다음 단계도 진행해 줘")
    );
    assert!(f.ui.prompt_suggestion(&f.thread, &queued).is_none());
    assert!(
        !f.ui
            .0
            .database
            .detail(&f.thread)?
            .to_string()
            .contains("다음 단계도 진행해 줘")
    );
    Ok(())
}

#[tokio::test]
async fn cancelling_an_unstarted_message_restores_the_completed_offer() -> Result<()> {
    let f = Fixture::open().await?;
    let turn = f.start()?;
    f.ui.0
        .finish_turn(&f.thread, &turn.run, "completed", None)?;
    turn.suggest("next");
    let expected = json!({"runId":turn.run,"text":"next"});
    assert_eq!(f.offer().await?, expected);
    let held = f.enqueue("defer_start")?;
    assert_eq!(f.offer().await?, Value::Null);
    f.cancel(&held)?;
    assert_eq!(f.offer().await?, expected);
    Ok(())
}

#[tokio::test]
async fn never_revive_a_suggestion_from_before_a_real_execution() -> Result<()> {
    for status in ["failed", "interrupted", "cancelled", "completed"] {
        let f = Fixture::open().await?;
        let old = f.start()?;
        old.suggest("old");
        f.ui.0.finish_turn(&f.thread, &old.run, "completed", None)?;
        let live = f.start()?;
        let queued = f.enqueue("queue_after_active")?;
        f.cancel(&queued)?;
        assert_eq!(f.offer().await?, Value::Null);
        assert!(!old.suggestions_enabled());
        f.ui.0.finish_turn(&f.thread, &live.run, status, None)?;
        assert_eq!(live.suggestions_enabled(), status == "completed");
        old.suggest("stale");
        assert_eq!(f.offer().await?, Value::Null, "{status}");
        if status == "completed" {
            live.suggest("current");
            assert_eq!(f.offer().await?, json!({"runId":live.run,"text":"current"}));
        }
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_never_widens_authority_or_revives_disabled_predictions() -> Result<()> {
    let f = Fixture::open().await?;
    let mut turn = f.start()?;
    let held = f.enqueue("queue_after_active")?;
    f.cancel(&held)?;
    f.ui.0
        .finish_turn(&f.thread, &turn.run, "completed", None)?;
    turn.external = Some(session(&["orchestration:read"])?);
    turn.suggest("external");
    assert_eq!(f.offer().await?, Value::Null);
    turn.external = None;
    turn.intent["continuation"] = json!("continue");
    assert!(!turn.suggestions_enabled());
    turn.intent["continuation"] = Value::Null;
    turn.suggest("current");
    assert_eq!(f.offer().await?["runId"], turn.run);
    let other = Fixture::open().await?;
    assert!(other.ui.prompt_suggestion(&f.thread, &turn.run).is_none());
    let reader = session(&["orchestration:read"])?;
    assert!(f.first(&session(&["terminal:read"])?).await.is_err());
    reader.revoked.cancel();
    assert!(f.first(&reader).await.is_err());
    for enabled in [false, true] {
        f.ui.call(
            "server.updateSettings",
            json!({"patch":{"promptSuggestionsEnabled":enabled}}),
        )
        .await?;
        if !enabled {
            turn.suggest("disabled");
        }
        assert_eq!(f.offer().await?, Value::Null);
    }
    Ok(())
}

#[test]
fn rank_by_execution_time_then_ordinal_without_skipping_real_failures() {
    let mut p = Projection(json!({"thread":{"id":"t"},"runs":[
        {"threadId":"t","id":"held","ordinal":1,"status":"completed","completedAt":"2026-12-12T11:31:00Z"},
        {"threadId":"t","id":"failed","ordinal":2,"status":"failed","completedAt":"2026-12-12T20:30:00+09:00"},
        {"threadId":"t","id":"q","ordinal":3,"status":"queued","startedAt":null},
        {"threadId":"t","id":"c","ordinal":4,"status":"cancelled","startedAt":null},
        {"threadId":"t","id":"d","ordinal":5,"status":"cancelled","startedAt":null}
    ]}));
    assert_eq!(suggestion_run(&p).unwrap()["id"], "held");
    p.0["runs"][1]["completedAt"] = json!("2026-12-12T20:31:00+09:00");
    assert_eq!(suggestion_run(&p).unwrap()["id"], "failed");
    p.0["runs"][1]["threadId"] = json!("elsewhere");
    assert!(suggestion_run(&p).is_none());
}

#[test]
fn skipped_queue_does_not_override_thread_boundaries() {
    for mut thread in [
        json!({"archivedAt":"now"}),
        json!({"deletedAt":"now"}),
        json!({"delegatedFrom":"parent"}),
        json!({"lineage":{"relationshipToParent":"subagent"}}),
        json!({"lineage":{"workflowStep":true}}),
        json!({"linkOrigin":{"access":"read-only"}}),
    ] {
        thread["id"] = json!("t");
        let p = Projection(json!({"thread":thread,"runs":[
            {"threadId":"t","id":"done","status":"completed","ordinal":1,"completedAt":"2026-12-12T11:31:00Z"},
            {"threadId":"t","id":"q","status":"cancelled","startedAt":null,"ordinal":2}
        ]}));
        assert!(suggestion_run(&p).is_none(), "{thread}");
    }
}
