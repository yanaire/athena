#![cfg(feature = "smoke")]
use serde_json::{Value, json};
use std::time::Duration;
use t3_server::{NativeHost, Options, Workspace};
use uuid::Uuid;

fn id() -> String {
    Uuid::new_v4().to_string()
}

async fn cmd(ui: &Workspace, mut input: Value) -> Value {
    input["threadId"] = ui.initial()["bootstrapThreadId"].clone();
    input["commandId"] = json!(id());
    ui.call("orchestration.dispatchCommand", input)
        .await
        .unwrap()
}

async fn until(ui: &Workspace, ready: impl Fn(&Value) -> bool) -> Value {
    let mut listener = ui.revisions();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            listener.borrow_and_update();
            let p = ui
                .call(
                    "orchestration.getThreadProjection",
                    json!({"threadId":ui.initial()["bootstrapThreadId"]}),
                )
                .await
                .unwrap();
            if ready(&p) {
                return p;
            }
            if let Some(error) = p["turnItems"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["type"] == "error")
            {
                panic!("Provider failed: {error}");
            }
            listener.changed().await.unwrap();
        }
    })
    .await
    .expect("Provider did not settle")
}

async fn install(ui: &Workspace, provider: &str, driver: &str) {
    let mut config = json!({"customModels":["test-model"]});
    if driver == "acpRegistry" {
        config["commandPath"] = json!(env!("CARGO_BIN_EXE_t3-offline-provider"));
        config["commandArgs"] = json!(["acp"]);
        config["source"] = json!("local");
    } else {
        config["binaryPath"] = json!(env!("CARGO_BIN_EXE_t3-offline-provider"));
    }
    ui.call("server.updateSettings",json!({"patch":{},"providerInstanceMutation":{"operation":"create","instanceId":provider,
        "instance":{"driver":driver,"environment":[{"name":"T3_FIXTURE_LEVEL","value":"test","sensitive":false}],"config":config}}})).await.unwrap();
}

#[tokio::test]
async fn acp_sessions_permission_modes_context_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let root = NativeHost::default_project(&state).unwrap();
    let host = NativeHost::start(Options::new(root, state)).await.unwrap();
    let ui = host.workspace();
    install(&ui, "demo", "acpRegistry").await;
    install(&ui, "secondary", "kiro").await;
    let bad = json!({"providerInstanceMutation":{"operation":"create","instanceId":"unsafe","instance":{"driver":"codex",
        "environment":[{"name":"API_KEY","value":"fake","sensitive":true}]}}});
    assert!(ui.call("server.updateSettings", bad).await.is_err());
    let config = ui.call("server.getConfig", json!({})).await.unwrap();
    assert!(
        config["providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["instanceId"] == "demo" && s["installed"] == true)
    );
    for (n, (provider, text)) in [
        ("demo", "one"),
        ("demo", "two"),
        ("secondary", "three"),
        ("demo", "fresh"),
        ("secondary", "five"),
    ]
    .into_iter()
    .enumerate()
    {
        cmd(&ui,json!({"type":"message.dispatch","text":text,"freshContext":text=="fresh","messageId":id(),"attachments":[],
            "modelSelection":{"instanceId":provider,"model":"test-model"},"dispatchMode":{"type":"start_immediately"}})).await;
        let p = until(&ui, |p| {
            p["runs"]
                .as_array()
                .unwrap()
                .last()
                .is_some_and(|r| r["status"] == "waiting")
        })
        .await;
        let req = p["runtimeRequests"].as_array().unwrap().last().unwrap();
        assert_eq!(req["kind"], "file-change");
        cmd(
            &ui,
            json!({"type":"runtime-request.respond","requestId":req["id"],"decision":"decline"}),
        )
        .await;
        let p = until(&ui, |p| p["runs"][n]["status"] == "completed").await;
        assert_eq!(p["messages"].as_array().unwrap().len(), (n + 1) * 2);
        assert_eq!(p["messages"][n * 2 + 1]["text"], "응답 완료");
        assert!(
            p["turnItems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["type"] == "command_execution"
                    && i["output"] == "denied"
                    && i["input"] == "Edit")
        );
        assert_eq!(
            p["providerSessions"][n]["driver"],
            if provider == "demo" {
                "acpRegistry"
            } else {
                "kiro"
            }
        );
    }
    host.stop().await.unwrap();
}

#[tokio::test]
async fn native_provider_commands_answer_and_resume() {
    for (driver, model) in [("muse", "muse-local"), ("pi", "local/test-model")] {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("data");
        let root = NativeHost::default_project(&state).unwrap();
        let host = NativeHost::start(Options::new(root, state)).await.unwrap();
        let ui = host.workspace();
        install(&ui, "fixture", driver).await;
        for i in 0..2 {
            cmd(&ui,json!({"type":"message.dispatch","text":"test","messageId":id(),"attachments":[],
                "modelSelection":{"instanceId":"fixture","model":model},"dispatchMode":{"type":"start_immediately"}})).await;
            let p = until(&ui, |p| p["runs"][i]["status"] == "waiting").await;
            cmd(&ui,json!({"type":"runtime-request.respond","requestId":p["runtimeRequests"][i]["id"],"decision":"accept"})).await;
            let p = until(&ui, |p| p["runs"][i]["status"] == "completed").await;
            assert_eq!(p["messages"][i * 2 + 1]["text"], "okay");
            assert_eq!(p["providerThreads"].as_array().unwrap().len(), 1);
            assert_eq!(p["providerSessions"][i]["driver"], driver);
        }
        host.stop().await.unwrap();
    }
}

async fn message(ui: &Workspace, text: &str, dispatch: Value) {
    cmd(
        ui,
        json!({"type":"message.dispatch","messageId":id(),"text":text,"attachments":[],
        "modelSelection":{"instanceId":"fixture","model":"test-model"},"dispatchMode":dispatch}),
    )
    .await;
}
async fn waiting(ui: &Workspace) -> Value {
    message(ui, "wait", json!({"type":"start_immediately"})).await;
    until(ui, |p| {
        p["turnItems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["output"] == "out" && i["status"] == "completed")
    })
    .await
}
#[tokio::test]
async fn steer_ack_moves_the_message_and_rejection_holds_it_for_review() {
    for (text, promote) in [("change", false), ("change", true), ("reject", false)] {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("data");
        let root = NativeHost::default_project(&state).unwrap();
        let host = NativeHost::start(Options::new(root, state)).await.unwrap();
        let ui = host.workspace();
        install(&ui, "fixture", "codex").await;
        let p = waiting(&ui).await;
        assert_eq!(p["plans"][0]["steps"][0]["status"], "running");
        assert_eq!(p["plans"][1]["markdown"], "Start here");
        let target = &p["runs"][0]["id"];
        if promote {
            message(&ui, text, json!({"type":"queue_after_active"})).await;
            let q = until(&ui, |p| p["runs"][1]["status"] == "queued").await;
            cmd(&ui,json!({"type":"queued-message.promote-to-steer","queuedRunId":q["runs"][1]["id"],"targetRunId":target})).await;
        } else {
            message(
                &ui,
                text,
                json!({"type":"steer_active","targetRunId":target}),
            )
            .await;
        }
        let p = until(&ui, |p| p["runs"][0]["status"] == "completed").await;
        if text == "reject" {
            assert_eq!(p["runs"][1]["queueHeld"], true);
            cmd(&ui, json!({"type":"queue.resume"})).await;
            let p = until(&ui, |p| p["runs"][1]["status"] == "completed").await;
            assert_eq!(p["messages"][3]["text"], "sent reject");
        } else {
            assert_eq!(p["runs"].as_array().unwrap().len(), 1);
            assert_eq!(p["messages"][1]["runId"], *target);
            assert_eq!(p["messages"][2]["text"], "steered");
            assert!(
                p["turnItems"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["text"] == "change"
                        && item["inputIntent"]
                            == if promote {
                                "promoted_queued_to_steer"
                            } else {
                                "steer"
                            })
            );
        }
        host.stop().await.unwrap();
    }
}

#[tokio::test]
async fn edit_move_cancel_resume_and_restart_queue() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let root = NativeHost::default_project(&state).unwrap();
    let host = NativeHost::start(Options::new(root, state)).await.unwrap();
    let ui = host.workspace();
    install(&ui, "fixture", "codex").await;
    let p = waiting(&ui).await;
    let target = &p["runs"][0]["id"];
    for text in ["first", "second", "third"] {
        message(&ui, text, json!({"type":"queue_after_active"})).await;
    }
    let p = until(&ui, |p| p["runs"][3]["status"] == "queued").await;
    cmd(&ui,json!({"type":"queued-run.reorder","runId":p["runs"][3]["id"],"beforeRunId":p["runs"][1]["id"]})).await;
    cmd(
        &ui,
        json!({"type":"queued-run.edit","runId":p["runs"][3]["id"],"text":"edited"}),
    )
    .await;
    let cancelled = &p["runs"][2]["id"];
    cmd(&ui, json!({"type":"queued-run.cancel","runId":cancelled})).await;
    message(
        &ui,
        "replacement",
        json!({"type":"restart_active","targetRunId":target}),
    )
    .await;
    let p = until(&ui, |p| {
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["completedAt"].is_string())
    })
    .await;
    assert_eq!(p["runs"][0]["status"], "interrupted");
    let replies = p["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .map(|m| m["text"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies, ["sent replacement", "sent edited", "sent first"]);
    assert_eq!(
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| &r["id"] == cancelled)
            .unwrap()["status"],
        "cancelled"
    );
    host.stop().await.unwrap();
}

async fn detail(ui: &Workspace, thread: &str) -> Value {
    ui.call(
        "orchestration.getThreadProjection",
        json!({"threadId":thread}),
    )
    .await
    .unwrap()
}

async fn on_thread(ui: &Workspace, thread: &str, mut command: Value) -> anyhow::Result<Value> {
    command["threadId"] = json!(thread);
    command["commandId"] = json!(id());
    ui.call("orchestration.dispatchCommand", command).await
}

#[tokio::test]
async fn fork_has_frozen_context_merge_back_is_one_shot_and_side_chat_lifecycle_follows_parent() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let root = NativeHost::default_project(&state).unwrap();
    let host = NativeHost::start(Options::new(root, state)).await.unwrap();
    let ui = host.workspace();
    install(&ui, "fixture", "codex").await;
    let parent = ui.initial()["bootstrapThreadId"]
        .as_str()
        .unwrap()
        .to_owned();
    message(&ui, "before", json!({"type":"start_immediately"})).await;
    let first = until(&ui, |p| p["runs"][0]["status"] == "completed").await;
    message(&ui, "secret-later", json!({"type":"start_immediately"})).await;
    until(&ui, |p| p["runs"][1]["status"] == "completed").await;
    let fork = json!({"type":"thread.fork","commandId":id(),"sourceThreadId":parent,"targetThreadId":"side",
        "sideChat":true,"sourcePoint":{"type":"run","runId":first["runs"][0]["id"]}});
    let a = ui
        .call("orchestration.dispatchCommand", fork.clone())
        .await
        .unwrap();
    assert_eq!(
        a,
        ui.call("orchestration.dispatchCommand", fork)
            .await
            .unwrap()
    );
    let side = detail(&ui, "side").await;
    assert_eq!(side["thread"]["lineage"]["rootThreadId"], parent);
    assert_eq!(side["visibleTurnItems"].as_array().unwrap().len(), 2);
    assert_eq!(side["visibleTurnItems"][0]["visibility"], "inherited");
    assert_eq!(side["turnItems"].as_array().unwrap().len(), 0);
    let nested = json!({"type":"thread.fork","commandId":id(),"sourceThreadId":"side","targetThreadId":"child",
        "sideChat":true,"sourcePoint":{"type":"latest_stable"}});
    assert!(
        ui.call("orchestration.dispatchCommand", nested)
            .await
            .is_err()
    );
    on_thread(
        &ui,
        "side",
        json!({"type":"message.dispatch","messageId":id(),"text":"side question","attachments":[],
        "dispatchMode":{"type":"start_immediately"}}),
    )
    .await
    .unwrap();
    let mut rev = ui.revisions();
    let p = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            rev.borrow_and_update();
            let p = detail(&ui, "side").await;
            if p["runs"][0]["completedAt"].is_string() {
                break p;
            }
            rev.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let answer = p["messages"][1]["text"].as_str().unwrap();
    assert!(
        answer.contains("before")
            && answer.contains("side question")
            && !answer.contains("secret-later")
    );
    assert_eq!(p["visibleTurnItems"].as_array().unwrap().len(), 4);
    assert_eq!(p["contextTransfers"][0]["status"], "consumed");
    assert!(
        !detail(&ui, &parent)
            .await
            .to_string()
            .contains("side question")
    );
    ui.call(
        "orchestration.dispatchCommand",
        json!({"commandId":id(),"type":"thread.merge_back",
        "sourceThreadId":"side","targetThreadId":parent,"sourcePoint":{"type":"latest_stable"}}),
    )
    .await
    .unwrap();
    message(&ui, "review side", json!({"type":"start_immediately"})).await;
    let merged = until(&ui, |p| p["runs"][2]["status"] == "completed").await;
    assert!(
        merged["messages"][5]["text"]
            .as_str()
            .unwrap()
            .contains("side question")
    );
    assert_eq!(merged["contextTransfers"][0]["status"], "consumed");
    message(&ui, "last", json!({"type":"start_immediately"})).await;
    let p = until(&ui, |p| p["runs"][3]["status"] == "completed").await;
    assert_eq!(p["messages"][7]["text"], "sent last");
    cmd(&ui, json!({"type":"thread.archive"})).await;
    assert!(detail(&ui, "side").await["thread"]["archivedAt"].is_string());
    cmd(&ui, json!({"type":"thread.unarchive"})).await;
    assert!(detail(&ui, "side").await["thread"]["archivedAt"].is_null());
    host.stop().await.unwrap();
}

fn git(cwd: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "user.name=Rust Test",
            "-c",
            "user.email=local@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}
fn repo(cwd: &std::path::Path) {
    std::fs::create_dir_all(cwd).unwrap();
    git(cwd, &["init", "-q", "-b", "main"]);
    std::fs::write(cwd.join("original"), "tracked\n").unwrap();
    std::fs::write(cwd.join(".gitignore"), "/ignored\n").unwrap();
    git(cwd, &["add", "."]);
    git(cwd, &["commit", "-q", "-m", "baseline"]);
}
async fn finish_waiting(ui: &Workspace, p: &Value) -> Value {
    message(
        ui,
        "change",
        json!({"type":"steer_active","targetRunId":p["runs"][0]["id"]}),
    )
    .await;
    until(ui, |p| p["runs"][0]["status"] == "completed").await
}

#[tokio::test]
async fn rewind_refuses_shared_checkout_and_preserves_git_index_in_isolated_worktree() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("root");
    let worktree = base.join("linked");
    repo(&root);
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let mut opts = Options::new(root.clone(), base.join("data"));
    opts.roots.push(worktree.clone());
    let host = NativeHost::start(opts).await.unwrap();
    let ui = host.workspace();
    let tid = ui.initial()["bootstrapThreadId"]
        .as_str()
        .unwrap()
        .to_owned();
    install(&ui, "fixture", "codex").await;
    cmd(
        &ui,
        json!({"type":"thread.metadata.update","worktreePath":worktree,"branch":"linked"}),
    )
    .await;
    let path = worktree.join("original");
    fs::write(&path, "my index\n").unwrap();
    git(&worktree, &["add", "original"]);
    fs::write(&path, "my local edits\n").unwrap();
    fs::write(worktree.join("old"), "untracked").unwrap();
    let p = waiting(&ui).await;
    fs::write(&path, "turn edit\n").unwrap();
    fs::write(worktree.join("binary"), [1u8, 0, 240, 212]).unwrap();
    fs::remove_file(worktree.join("old")).unwrap();
    fs::write(worktree.join("ignored"), "keep").unwrap();
    let done = finish_waiting(&ui, &p).await;
    let a = &done["checkpoints"][0];
    let rollback = json!({"type":"checkpoint.rollback","scopeId":a["scopeId"],"checkpointId":a["id"],"restoreFiles":true});
    assert_eq!(done["checkpoints"][1]["files"].as_array().unwrap().len(), 3);
    let diff = ui
        .call(
            "orchestration.getTurnDiff",
            json!({"threadId":tid,"fromTurnCount":0,"toTurnCount":1}),
        )
        .await
        .unwrap();
    assert!(diff["diff"].as_str().unwrap().contains("my local edits"));
    cmd(&ui,json!({"type":"thread.fork","sourceThreadId":tid,"targetThreadId":"sharing","sourcePoint":{"type":"latest_stable"}})).await;
    assert!(
        on_thread(&ui, &tid, rollback.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("shares")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "turn edit\n");
    on_thread(&ui, "sharing", json!({"type":"thread.delete"}))
        .await
        .unwrap();
    let mut rollback = rollback;
    rollback["commandId"] = json!(id());
    rollback["threadId"] = json!(tid);
    let result = ui
        .call("orchestration.dispatchCommand", rollback.clone())
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "my local edits\n");
    assert_eq!(git(&worktree, &["show", ":original"]), "my index");
    assert_eq!(
        fs::read_to_string(worktree.join("old")).unwrap(),
        "untracked"
    );
    assert_eq!(
        fs::read_to_string(worktree.join("ignored")).unwrap(),
        "keep"
    );
    assert!(!worktree.join("binary").exists());
    assert_eq!(
        fs::read_to_string(root.join("original")).unwrap(),
        "tracked\n"
    );
    assert_eq!(detail(&ui, &tid).await["messages"], json!([]));
    fs::write(&path, "later").unwrap();
    assert_eq!(
        ui.call("orchestration.dispatchCommand", rollback)
            .await
            .unwrap(),
        result
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "later");
    host.stop().await.unwrap();
}

#[tokio::test]
async fn checkpoints_track_multiple_repositories_and_support_conversation_only_rewind() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("plain");
    let left = root.join("left");
    let right = root.join("right");
    repo(&left);
    repo(&right);
    let host = NativeHost::start(Options::new(root.clone(), dir.path().join("state")))
        .await
        .unwrap();
    let ui = host.workspace();
    let info = ui.initial();
    let tid = info["bootstrapThreadId"].as_str().unwrap();
    install(&ui, "fixture", "codex").await;
    ui.call(
        "projects.mutate",
        json!({"type":"project.update","commandId":id(),"projectId":info["bootstrapProjectId"],
        "trackFolders":[{"name":"Left","path":left},{"name":"Right","path":right}]}),
    )
    .await
    .unwrap();
    let p = waiting(&ui).await;
    std::fs::write(left.join("original"), "left changed").unwrap();
    std::fs::write(right.join("new"), "right changed").unwrap();
    let p = finish_waiting(&ui, &p).await;
    let diff = ui
        .call(
            "orchestration.getFullThreadDiff",
            json!({"threadId":tid,"toTurnCount":1}),
        )
        .await
        .unwrap();
    assert_eq!(diff["diff"], "");
    assert_eq!(diff["repositories"].as_array().unwrap().len(), 2);
    assert_eq!(diff["repositories"][1]["relativePath"], "right");
    assert!(
        diff["repositories"][1]["diff"]
            .as_str()
            .unwrap()
            .contains("right changed")
    );
    let a = &p["checkpoints"][0];
    let mut rollback = json!({"type":"checkpoint.rollback","scopeId":a["scopeId"],"checkpointId":a["id"],"restoreFiles":true});
    assert!(on_thread(&ui, tid, rollback.clone()).await.is_err());
    rollback["restoreFiles"] = json!(false);
    on_thread(&ui, tid, rollback).await.unwrap();
    assert_eq!(detail(&ui, tid).await["turnItems"], json!([]));
    assert_eq!(
        std::fs::read_to_string(right.join("new")).unwrap(),
        "right changed"
    );
    message(&ui, "new message", json!({"type":"start_immediately"})).await;
    let p = until(&ui, |p| p["runs"][0]["status"] == "completed").await;
    assert_eq!(p["messages"][1]["text"], "sent new message");
    host.stop().await.unwrap();
}

fn schedule(ui: &Workspace, schedule: Value) -> Value {
    json!({"commandId":id(),"title":"Build summary","prompt":"Review {{body.id}}. {{body.notes}}",
        "modelSelection":{"instanceId":"fixture","model":"test-model"},"threadId":ui.initial()["bootstrapThreadId"],
        "projectId":ui.initial()["bootstrapProjectId"],"threadMode":"continue",
        "workspaceStrategy":{"type":"root"},"runtimeMode":"approval-required","interactionMode":"default",
        "schedule":schedule,"enabled":true})
}

async fn task_state(ui: &Workspace, key: &Value) -> Value {
    let tasks = ui
        .call("scheduledTasks.subscribe", json!({}))
        .await
        .unwrap();
    assert!(!tasks["timeZone"].as_str().unwrap().is_empty());
    tasks["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == *key)
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn scheduled_once_restart_and_manual_fresh_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let opts = Options::new(NativeHost::default_project(&state).unwrap(), state);
    let host = NativeHost::start(opts.clone()).await.unwrap();
    let ui = host.workspace();
    install(&ui, "fixture", "codex").await;
    let too_soon = schedule(&ui, json!({"type":"interval","everyMs":999}));
    assert!(ui.call("scheduledTasks.upsert", too_soon).await.is_err());
    let invalid = schedule(&ui, json!({"type":"once","runAt":"2020-01-01T00:00:00Z"}));
    assert!(ui.call("scheduledTasks.upsert", invalid).await.is_err());
    let at = (chrono::Utc::now() + chrono::Duration::milliseconds(850)).to_rfc3339();
    let input = schedule(&ui, json!({"type":"once","runAt":at}));
    let saved = ui
        .call("scheduledTasks.upsert", input.clone())
        .await
        .unwrap();
    assert_eq!(
        saved,
        ui.call("scheduledTasks.upsert", input).await.unwrap()
    );
    let key = saved["task"]["id"].clone();
    drop(ui);
    host.stop().await.unwrap();
    let host = NativeHost::start(opts).await.unwrap();
    let ui = host.workspace();
    let p = until(&ui, |p| p["runs"][0]["status"] == "completed").await;
    assert_eq!(p["messages"][0]["scheduledTaskId"], key);
    assert_eq!(p["messages"][0]["createdBy"], "system");
    assert!(
        p["messages"][1]["text"]
            .as_str()
            .unwrap()
            .contains("sent this request automatically")
    );
    let saved = task_state(&ui, &key).await;
    assert_eq!(saved["runCount"], 1);
    assert_eq!(saved["lastRunStatus"], "succeeded");
    assert_eq!(saved["enabled"], false);
    assert!(saved["nextRunAt"].is_null());
    let mut edit = schedule(&ui, json!({"type":"interval","everyMs":60000}));
    edit["enabled"] = json!(false);
    edit["id"] = key.clone();
    edit["threadMode"] = json!("fresh_session");
    edit["requireExisting"] = json!(true);
    ui.call("scheduledTasks.upsert", edit.clone())
        .await
        .unwrap();
    ui.call("scheduledTasks.runNow", json!({"id":key}))
        .await
        .unwrap();
    let p = until(&ui, |p| p["runs"][1]["status"] == "completed").await;
    assert_eq!(p["runs"][1]["freshContext"], true);
    let saved = task_state(&ui, &key).await;
    assert_eq!(saved["runCount"], 2);
    let enabled = ui
        .call(
            "scheduledTasks.setEnabled",
            json!({"id":key,"enabled":true}),
        )
        .await
        .unwrap();
    assert!(enabled["task"]["nextRunAt"].is_string());
    ui.call("scheduledTasks.delete", json!({"id":key}))
        .await
        .unwrap();
    edit["commandId"] = json!(id());
    assert!(ui.call("scheduledTasks.upsert", edit).await.is_err());
    assert!(task_state(&ui, &key).await.is_null());
    host.stop().await.unwrap();
}

#[tokio::test]
async fn signed_hook_filter_replay_rotation_and_storage() {
    use hmac::{Hmac, Mac};
    use reqwest::StatusCode;
    use sha2::Sha256;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let opts = Options::new(NativeHost::default_project(&state).unwrap(), state.clone());
    let host = t3_server::start(opts).await.unwrap();
    let ui = host.workspace();
    install(&ui, "fixture", "codex").await;
    let secret = "test-ephemeral-signature-secret";
    let input = schedule(
        &ui,
        json!({"type":"webhook","signature":{"header":"X-Verify","encoding":"hex","prefix":"sha256=","secret":secret},
        "dedupe":{"replayKey":"{{body.id}}"},"filters":[{"op":"equals","path":"body.events[].name","value":"deliver"}]}),
    );
    let data = ui.call("scheduledTasks.upsert", input).await.unwrap();
    assert!(!data.to_string().contains(secret));
    let task = &data["task"];
    let key = &task["id"];
    let url = task["webhook"]["url"].as_str().unwrap();
    let client = reqwest::Client::new();
    assert_eq!(
        client.head(url).send().await.unwrap().status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        client.get(url).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let post = |body: &str| {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        client
            .post(url)
            .header(
                "x-verify",
                format!("sha256={:x}", mac.finalize().into_bytes()),
            )
            .header("authorization", "Bearer fake-never-stored")
            .body(body.to_owned())
    };
    assert_eq!(
        post("{}").send().await.unwrap().headers()["x-t3-hook-outcome"],
        "filtered"
    );
    let raw = r#"{"id":12,"events":[{"name":"deliver"}],"secret":"never-retained"}"#;
    let first = post(raw).send().await.unwrap();
    assert_eq!(first.status(), StatusCode::ACCEPTED);
    let result = first.json::<Value>().await.unwrap();
    assert_eq!(
        post(raw).send().await.unwrap().headers()["x-t3-hook-outcome"],
        "duplicate"
    );
    let p = until(&ui, |p| p["runs"][0]["status"] == "completed").await;
    assert!(
        p["messages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("untrusted data")
    );
    assert_eq!(task_state(&ui, key).await["runCount"], 1);
    let rows = ui
        .call(
            "scheduledTasks.listWebhookDeliveries",
            json!({"id":key,"acceptAnyOutcome":true}),
        )
        .await
        .unwrap();
    assert_eq!(rows["deliveries"].as_array().unwrap().len(), 4);
    let detail = ui
        .call(
            "scheduledTasks.getWebhookDelivery",
            json!({"id":key,"deliveryId":result["deliveryId"]}),
        )
        .await
        .unwrap();
    assert_eq!(detail["delivery"]["missingFields"], json!(["body.notes"]));
    assert_eq!(detail["delivery"]["signatureVerified"], true);
    assert!(!detail.to_string().contains("never-stored"));
    assert!(!detail.to_string().contains("never-retained"));
    let rotated = ui
        .call("scheduledTasks.rotateWebhookToken", json!({"id":key}))
        .await
        .unwrap();
    assert_ne!(rotated["task"]["webhook"]["url"], url);
    assert_eq!(
        post(raw).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    drop(ui);
    host.stop().await.unwrap();
    for name in ["t3-code.sqlite", "t3-code.sqlite-wal"] {
        if let Ok(contents) = std::fs::read(state.join(name)) {
            let bytes = String::from_utf8_lossy(&contents);
            assert!(!bytes.contains(secret));
            assert!(!bytes.contains(url.rsplit('/').next().unwrap()));
        }
    }
}

#[tokio::test]
async fn desktop_hook_listener_is_opt_in_isolated_and_persistent() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let opts = Options::new(NativeHost::default_project(&state).unwrap(), state);
    let host = NativeHost::start(opts.clone()).await.unwrap();
    let ui = host.workspace();
    install(&ui, "fixture", "codex").await;
    let before = ui.call("desktop.webhooks", json!({})).await.unwrap();
    assert!(before["origin"].is_null() && before["saved"].is_null());
    let data = ui
        .call(
            "scheduledTasks.upsert",
            schedule(
                &ui,
                json!({"type":"webhook","signature":null,
        "dedupe":{"coalesceKey":"{{query.build}}","coalesceWindowSeconds":10}}),
            ),
        )
        .await
        .unwrap();
    let key = &data["task"]["id"];
    assert!(data["task"]["webhook"]["url"].is_null());
    let enabled = ui
        .call("desktop.webhooks", json!({"enabled":true}))
        .await
        .unwrap();
    let origin = enabled["origin"].as_str().unwrap();
    let task = task_state(&ui, key).await;
    let url = task["webhook"]["url"].as_str().unwrap();
    let client = reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    assert_eq!(
        client
            .get(format!("{origin}/api/projects"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        client
            .get(url)
            .header("origin", "https://different.invalid")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let post = |n| {
        client
            .post(url)
            .query(&[("build", "branch-1")])
            .json(&json!({"id":n}))
    };
    assert_eq!(
        post("first").send().await.unwrap().headers()["x-t3-hook-outcome"],
        "accepted"
    );
    assert_eq!(
        post("last").send().await.unwrap().headers()["x-t3-hook-outcome"],
        "coalesced"
    );
    assert_eq!(task_state(&ui, key).await["runCount"], 0);
    drop(ui);
    host.stop().await.unwrap();
    let host = NativeHost::start(opts).await.unwrap();
    let ui = host.workspace();
    assert_eq!(task_state(&ui, key).await["webhook"]["url"], url);
    let mut revision = ui.revisions();
    tokio::time::timeout(Duration::from_secs(17), async {
        loop {
            revision.borrow_and_update();
            if task_state(&ui, key).await["lastRunStatus"] == "succeeded" {
                break;
            }
            revision.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(task_state(&ui, key).await["runCount"], 1);
    let p = until(&ui, |p| p["runs"][0]["status"] == "completed").await;
    assert!(p["messages"][0]["text"].as_str().unwrap().contains("last"));
    ui.call("desktop.webhooks", json!({"enabled":false}))
        .await
        .unwrap();
    assert!(client.get(url).send().await.is_err());
    host.stop().await.unwrap();
}

#[tokio::test]
async fn workflow_runs_a_real_agent_thread_and_continues_it() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("data");
    let root = NativeHost::default_project(&state).unwrap();
    let host = NativeHost::start(Options::new(root, state)).await.unwrap();
    let ui = host.workspace();
    install(&ui, "fixture", "codex").await;
    ui.call(
        "server.updateSettings",
        json!({"patch":{"workflowsEnabled":true}}),
    )
    .await
    .unwrap();
    let source = r#"
        const {workflow,agent}=T3;
        workflow('review',{version:1,payload:Schema.String},Effect.fn(function* (project){
            const a = yield* agent("initial",{project,model:{instanceId:"fixture",model:"test-model"},brief:"hello"});
            const b = yield* agent("more",{thread:a.thread,brief:"follow-up"});
            return [a.value,b.value];
        }));
    "#;
    let result = ui
        .call(
            "workflows.saveDefinition",
            json!({"name":"agent.ts","source":source}),
        )
        .await
        .unwrap();
    assert_eq!(result["problems"], json!([]));
    let input = json!({"workflow":"review","payload":ui.initial()["bootstrapProjectId"]});
    let run = ui.call("workflows.start", input).await.unwrap();
    let mut revisions = ui.revisions();
    let done = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            revisions.borrow_and_update();
            let v = ui.call("workflows.get", run.clone()).await.unwrap();
            assert_ne!(v["run"]["status"], "paused", "{v}");
            if v["run"]["status"] == "completed" {
                break v;
            }
            revisions.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(
        done["run"]["result"],
        json!(["sent hello", "sent follow-up"])
    );
    assert_eq!(done["steps"][0]["threadId"], done["steps"][1]["threadId"]);
    let p = ui
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":done["steps"][0]["threadId"]}),
        )
        .await
        .unwrap();
    assert_eq!(p["thread"]["lineage"]["workflowStep"], true);
    assert_eq!(p["thread"]["workflowRun"]["runId"], run["runId"]);
    assert_eq!(p["runs"].as_array().unwrap().len(), 2);
    host.stop().await.unwrap();
}
