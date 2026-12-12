//! v0.1.15 runtimeLayer.test.ts: prompt recovery and local project moves.
//! Real local dispatch, startup recovery, claims and callbacks; no
//! listener, account, provider executable or schedule service.
use super::*;
use crate::{Options, Workspace, auth, server};
use std::path::Path;

fn open(dir: &Path) -> Result<Workspace> {
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    Ok(Workspace(server::open_control(
        Options::new(project, dir.join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?))
}

async fn restart(dir: &Path, ui: Workspace) -> Result<Workspace> {
    let former = Arc::downgrade(&ui.0);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, || open(dir)).await?;
    // open_host runs this before supervise/drain. Keep every service offline.
    ui.0.recover()?;
    Ok(ui)
}

fn send(thread: &str, text: &str, mode: &str) -> Value {
    json!({"type":"message.dispatch","threadId":thread,"commandId":id(),
        "messageId":id(),"text":text,"createdBy":"user","creationSource":"web",
        "attachments":[],"dispatchMode":{"type":mode}})
}

async fn dispatch(ui: &Workspace, input: Value) -> Result<Value> {
    ui.call("orchestration.dispatchCommand", input).await
}

async fn projection(ui: &Workspace, thread: &str) -> Result<Value> {
    ui.call(
        "orchestration.getThreadProjection",
        json!({"threadId":thread}),
    )
    .await
}

// Replace only the model: the same outbox reader, provider input, assistant
// callback and durable turn completion used by drain still run.
async fn echo_next(ui: &Workspace, thread: &str, expected: &str) -> Result<Value> {
    let pending = ui.0.pending()?;
    assert_eq!(pending, [(thread.to_owned(), expected.to_owned())]);
    let turn =
        ui.0.claim(thread, expected)?
            .context("missing queued request")?;
    assert!(ui.0.claim(thread, expected)?.is_none());
    assert!(ui.0.pending()?.is_empty());
    let prompt = turn.prompt()?;
    turn.assistant(&id(), format!("echo:{prompt}"), false)
        .await?;
    ui.0.finish_turn(thread, expected, "completed", None)?;
    assert!(ui.0.claim(thread, expected)?.is_none());
    assert_eq!(turn.provider, required(&turn.selection, "instanceId")?);
    assert_eq!(turn.model, required(&turn.selection, "model")?);
    Ok(turn.selection)
}

#[tokio::test]
async fn restart_holds_an_unclaimed_prompt_until_explicit_resume() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let request = send(&thread, "First", "start_immediately");
    let receipt = dispatch(&ui, request.clone()).await?;
    let before = projection(&ui, &thread).await?;
    let run = required(&before["runs"][0], "id")?;
    // Merely reconnecting a client to the same running host is not
    // server recovery (docs/user/composer.md#queued-messages).
    let host = ui.0.clone();
    drop(ui);
    let ui = Workspace(host);
    let shell = ui.call("orchestration.subscribeShell", json!({})).await?;
    assert_eq!(shell["snapshot"]["threads"][0]["id"], thread);
    assert_eq!(projection(&ui, &thread).await?, before);
    assert_eq!(ui.0.pending()?, [(thread.clone(), run.to_owned())]);
    let ui = restart(root.path(), ui).await?;
    assert!(
        ui.0.pending()?.is_empty(),
        "restart must not send the saved prompt"
    );
    let held = projection(&ui, &thread).await?;
    assert_eq!(held["thread"]["updatedAt"], before["thread"]["updatedAt"]);
    assert_eq!(held["messages"], before["messages"]);
    assert_eq!(held["runs"][0]["status"], "queued");
    assert_eq!(held["runs"][0]["queueHeld"], true);
    assert_eq!(held["runs"][0]["queuePosition"], 1);
    assert_eq!(held["nodes"][0]["status"], "pending");
    let item = &held["turnItems"][0];
    assert_eq!(item["inputIntent"], "queued_turn");
    assert_eq!(item["status"], "pending");
    assert!(item["startedAt"].is_null() && item["completedAt"].is_null());
    let revision = *ui.revisions().borrow();
    ui.0.recover()?;
    assert_eq!(*ui.revisions().borrow(), revision);
    assert_eq!(projection(&ui, &thread).await?, held);
    let ui = restart(root.path(), ui).await?;
    assert_eq!(dispatch(&ui, request).await?, receipt);
    assert!(ui.0.claim(&thread, run)?.is_none());
    let resume = json!({"type":"queue.resume","commandId":id(),"threadId":thread});
    let resumed = dispatch(&ui, resume.clone()).await?;
    assert_eq!(ui.0.pending()?.len(), 1);
    // The first resume committed, but the app exited again before claim.
    // A stale retry is not new permission to send from the held queue.
    let ui = restart(root.path(), ui).await?;
    assert_eq!(dispatch(&ui, resume).await?, resumed);
    assert!(ui.0.pending()?.is_empty());
    dispatch(
        &ui,
        json!({"type":"queue.resume","commandId":id(),"threadId":thread}),
    )
    .await?;
    echo_next(&ui, &thread, run).await?;
    let ui = restart(root.path(), ui).await?;
    assert!(ui.0.pending()?.is_empty());
    let done = projection(&ui, &thread).await?;
    assert_eq!(done["runs"].as_array().unwrap().len(), 1);
    assert_eq!(done["runs"][0]["status"], "completed");
    assert_eq!(done["messages"].as_array().unwrap().len(), 2);
    assert_eq!(done["messages"][1]["text"], "echo:First");
    for item in [&done["turnItems"][0], &done["visibleTurnItems"][0]["item"]] {
        assert_eq!(item["inputIntent"], "turn_start");
        assert_eq!(item["status"], "completed");
        assert!(item["completedAt"].is_string());
    }
    Ok(())
}

#[tokio::test]
async fn restart_recovers_a_legacy_fifo_without_reviving_cancelled_input() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let account = json!({"driver":"codex","displayName":"Same label"});
    ui.call(
        "server.updateSettings",
        json!({"patch":{"providerInstances":{
            "team_a":account,"team_b":account
        }}}),
    )
    .await?;
    let a = json!({"instanceId":"team_a","model":"same","options":{"reasoningEffort":"medium","fast":false}});
    let b = json!({"instanceId":"team_b","model":"same","options":{"reasoningEffort":"high","fast":true}});
    let messages = [
        ("A", &a),
        ("cancel-before", &b),
        ("B", &b),
        ("cancel-after", &a),
        ("C", &a),
    ];
    for (text, selection) in messages {
        let mode = if text == "A" {
            "start_immediately"
        } else {
            "queue_after_active"
        };
        let mut request = send(&thread, text, mode);
        request["modelSelection"] = selection.clone();
        dispatch(&ui, request).await?;
    }
    let before = projection(&ui, &thread).await?;
    let runs = before["runs"].as_array().unwrap();
    let cancel = |i: usize| json!({"type":"queued-run.cancel","commandId":id(),"threadId":thread,"runId":runs[i]["id"]});
    dispatch(&ui, cancel(1)).await?;
    // Legacy projections need not contain display hints. The committed
    // outbox row order, not stale or missing hints, determines delivery.
    ui.0.database.transaction(|db, _| {
        let mut p = Projection::load(db, &thread)?;
        for run in p
            .rows_mut("runs")
            .iter_mut()
            .filter(|run| run["status"] == "queued")
        {
            run.as_object_mut().unwrap().remove("queueHeld");
            run.as_object_mut().unwrap().remove("queuePosition");
        }
        p.save_preserving_activity(db)
    })?;
    let ui = restart(root.path(), ui).await?;
    assert!(ui.0.pending()?.is_empty());
    dispatch(&ui, cancel(3)).await?;
    let ui = restart(root.path(), ui).await?;
    let saved = projection(&ui, &thread).await?;
    for (index, slot) in [0, 2, 4].into_iter().enumerate() {
        let run = &saved["runs"][slot];
        assert_eq!(&run["modelSelection"], messages[slot].1);
        assert_eq!(run["queuePosition"], index + 1);
        assert_eq!(run["queueHeld"], true);
        assert_eq!(run["status"], "queued");
    }
    for slot in [1, 3] {
        assert_eq!(saved["runs"][slot]["status"], "cancelled");
    }
    dispatch(
        &ui,
        json!({"type":"queue.resume","commandId":id(),"threadId":thread}),
    )
    .await?;
    for slot in [0, 2, 4] {
        let claimed = echo_next(&ui, &thread, required(&runs[slot], "id")?).await?;
        assert_eq!(&claimed, messages[slot].1);
    }
    let ui = restart(root.path(), ui).await?;
    assert!(ui.0.pending()?.is_empty());
    let done = projection(&ui, &thread).await?;
    let replies = done["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .map(|m| m["text"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies, ["echo:A", "echo:B", "echo:C"]);
    Ok(())
}

#[tokio::test]
async fn restart_does_not_requeue_a_claimed_turn_or_release_a_hold() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    dispatch(&ui, send(&thread, "active", "start_immediately")).await?;
    let first = ui.0.pending()?[0].1.clone();
    drop(ui.0.claim(&thread, &first)?.context("claim")?);
    dispatch(&ui, send(&thread, "next", "queue_after_active")).await?;
    let ui = restart(root.path(), ui).await?;
    let p = projection(&ui, &thread).await?;
    assert_eq!(p["runs"][0]["status"], "interrupted");
    assert_eq!(p["runs"][1]["queueHeld"], true);
    assert!(ui.0.pending()?.is_empty());
    let ui = restart(root.path(), ui).await?;
    dispatch(
        &ui,
        json!({"type":"queue.resume","commandId":id(),"threadId":thread}),
    )
    .await?;
    echo_next(&ui, &thread, required(&p["runs"][1], "id")?).await?;
    assert!(ui.0.pending()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn restart_leaves_non_chat_outbox_and_deferred_preparation_alone() -> Result<()> {
    for (kind, mode) in [
        ("deferred", "defer_start"),
        ("scheduled", "start_immediately"),
        ("agent", "start_immediately"),
        ("worktree", "start_immediately"),
    ] {
        let root = tempfile::tempdir()?;
        let ui = open(root.path())?;
        let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
        let mut request = send(&thread, kind, mode);
        match kind {
            "scheduled" => {
                request["creationSource"] = json!("server");
                request["createdBy"] = json!("system");
                request["scheduledTaskId"] = json!("synthetic-only");
            }
            "agent" => {
                request["creationSource"] = json!("mcp");
                request["createdBy"] = json!("agent");
            }
            "worktree" => request["dispatchMode"]["workspaceStrategy"] = json!({"type":"worktree"}),
            _ => (),
        }
        dispatch(&ui, request).await?;
        let before = projection(&ui, &thread).await?;
        let ready = ui.0.pending()?;
        let ui = restart(root.path(), ui).await?;
        assert_eq!(ui.0.pending()?, ready, "{kind}");
        assert_eq!(projection(&ui, &thread).await?, before, "{kind}");
    }
    Ok(())
}

#[tokio::test]
async fn restart_between_claims_keeps_manual_order_and_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    dispatch(&ui, send(&thread, "A", "start_immediately")).await?;
    for text in ["B", "C"] {
        dispatch(&ui, send(&thread, text, "queue_after_active")).await?;
    }
    let before = projection(&ui, &thread).await?;
    let runs = before["runs"].as_array().unwrap();
    echo_next(&ui, &thread, required(&runs[0], "id")?).await?;
    dispatch(
        &ui,
        json!({"type":"queued-run.edit","commandId":id(),"threadId":thread,
        "runId":runs[2]["id"],"text":"C (edited)"}),
    )
    .await?;
    dispatch(
        &ui,
        json!({"type":"queued-run.reorder","commandId":id(),"threadId":thread,
        "runId":runs[2]["id"],"beforeRunId":runs[1]["id"]}),
    )
    .await?;
    let ui = restart(root.path(), ui).await?;
    assert!(ui.0.pending()?.is_empty());
    let held = projection(&ui, &thread).await?;
    assert_eq!(held["runs"][0]["status"], "completed");
    assert_eq!(held["runs"][1]["id"], runs[2]["id"]);
    assert_eq!(held["runs"][1]["queuePosition"], 1);
    assert_eq!(held["runs"][2]["queuePosition"], 2);
    dispatch(
        &ui,
        json!({"type":"queue.resume","commandId":id(),"threadId":thread}),
    )
    .await?;
    for slot in [2, 1] {
        echo_next(&ui, &thread, required(&runs[slot], "id")?).await?;
    }
    let done = projection(&ui, &thread).await?;
    assert_eq!(done["messages"][4]["text"], "echo:C (edited)");
    assert_eq!(done["messages"][5]["text"], "echo:B");
    assert!(ui.0.pending()?.is_empty());
    Ok(())
}

// v0.1.15 ThreadWorkspaceService.moveWorkspace and docs/user/thread-sidebar.md.
// Both folders are inside the fixture's already selected local workspace.
fn project_target(ui: &Workspace, thread: &str) -> Result<(Value, PathBuf)> {
    let destination = ui.0.roots.project.join("destination");
    std::fs::create_dir(&destination)?;
    let project =
        ui.0.database
            .ensure_project(&destination, Some("Destination"))?;
    let request =
        json!({"threadId":thread,"target":{"type":"project","projectId":project["projectId"]}});
    Ok((request, destination))
}

#[tokio::test]
async fn project_move_keeps_the_conversation_and_account_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let source = ui.0.roots.project.clone();
    let (target, destination) = project_target(&ui, &thread)?;
    let project = target["target"]["projectId"].clone();
    let account = json!({"driver":"codex","displayName":"Same label"});
    ui.call(
        "server.updateSettings",
        json!({"patch":{"providerInstances":{
            "team_a":account,"team_b":account
        }}}),
    )
    .await?;
    let updated = ui
        .call(
            "projects.mutate",
            json!({"type":"project.update","commandId":id(),"projectId":project,
                "defaultModelSelection":{"instanceId":"team_b","model":"same"}}),
        )
        .await?;
    assert_eq!(updated["defaultModelSelection"]["instanceId"], "team_b");
    let selected =
        json!({"instanceId":"team_a","model":"same","options":{"reasoningEffort":"high"}});
    let file = source.join("note.txt");
    std::fs::write(&file, b"original file")?;
    let attachment = ui.attach_file(file.clone()).await?;
    let mut first = send(&thread, "First", "start_immediately");
    first["modelSelection"] = selected.clone();
    first["attachments"] = json!([attachment]);
    dispatch(&ui, first).await?;
    let sent = projection(&ui, &thread).await?;
    let run = required(&sent["runs"][0], "id")?;
    let turn = ui.0.claim(&thread, run)?.context("claim")?;
    assert_eq!(turn.cwd, source);
    turn.bind("fixture-session").await?;
    assert!(
        ui.call("threads.moveWorkspace", target.clone())
            .await
            .is_err()
    );
    turn.assistant(&id(), "Original response".into(), false)
        .await?;
    ui.0.finish_turn(&thread, run, "completed", None)?;
    drop(turn);
    let before = projection(&ui, &thread).await?;
    assert!(before["thread"]["activeProviderThreadId"].is_string());
    assert_eq!(before["messages"][0]["attachments"], json!([attachment]));
    // Native window_state keeps unsent drafts by thread ID, not in provider history.
    let draft = json!({"drafts":{(thread.clone()):{"text":"not sent","attachments":[attachment]}}});
    ui.save_window_state(draft.clone())?;
    let moved = ui.call("threads.moveWorkspace", target).await?;
    assert_eq!(moved, json!({"projectId":project,"cwd":destination}));
    let ui = restart(root.path(), ui).await?;
    let after = projection(&ui, &thread).await?;
    assert_eq!(after["thread"]["id"], thread);
    assert_eq!(after["thread"]["projectId"], project);
    assert_eq!(after["thread"]["providerInstanceId"], "team_a");
    assert_eq!(after["thread"]["modelSelection"], selected);
    assert!(after["thread"]["worktreePath"].is_null());
    assert!(after["thread"]["activeProviderThreadId"].is_null());
    for key in ["messages", "turnItems", "visibleTurnItems", "runs"] {
        assert_eq!(after[key], before[key]);
    }
    assert_eq!(ui.window_state()?, draft);
    let (bytes, metadata) = ui.0.attachment(required(&attachment, "id")?)?;
    assert_eq!(metadata, attachment);
    assert_eq!(std::fs::read(bytes)?, b"original file");
    assert_eq!(std::fs::read(file)?, b"original file");
    assert!(!destination.join("note.txt").exists());
    dispatch(&ui, send(&thread, "Next", "start_immediately")).await?;
    let sent = projection(&ui, &thread).await?;
    let run = required(&sent["runs"][1], "id")?;
    let turn = ui.0.claim(&thread, run)?.context("claim")?;
    assert_eq!(turn.cwd, destination);
    assert_eq!(turn.provider, "team_a");
    assert_eq!(turn.selection, selected);
    assert!(turn.session.is_none());
    let history = turn.handoff()?.context("history")?;
    assert!(history.contains("First") && history.contains("Original response"));
    assert!(!history.contains("note.txt"));
    assert!(!history.contains("not sent"));
    ui.0.finish_turn(&thread, run, "completed", None)?;
    let previous = &before["thread"]["projectId"];
    let back = ui
        .call(
            "threads.moveWorkspace",
            json!({"threadId":thread,"target":{"type":"project","projectId":previous}}),
        )
        .await?;
    assert_eq!(back, json!({"projectId":previous,"cwd":source}));
    assert_eq!(ui.window_state()?, draft);
    Ok(())
}

#[tokio::test]
async fn project_move_refuses_archived_threads_until_restored() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let (target, destination) = project_target(&ui, &thread)?;
    let command = |kind: &str| json!({"type":kind,"threadId":thread,"commandId":id()});
    dispatch(&ui, send(&thread, "Earlier", "start_immediately")).await?;
    let queued = projection(&ui, &thread).await?;
    echo_next(&ui, &thread, required(&queued["runs"][0], "id")?).await?;
    dispatch(&ui, command("thread.archive")).await?;
    let ui = restart(root.path(), ui).await?;
    let archived = projection(&ui, &thread).await?;
    assert!(archived["thread"]["archivedAt"].is_string());
    let revision = *ui.revisions().borrow();
    let result = ui.call("threads.moveWorkspace", target.clone()).await;
    assert_eq!(result.unwrap_err().to_string(), "Thread is unavailable.");
    assert_eq!(projection(&ui, &thread).await?, archived);
    assert_eq!(*ui.revisions().borrow(), revision);
    dispatch(&ui, command("thread.unarchive")).await?;
    let moved = ui.call("threads.moveWorkspace", target).await?;
    assert_eq!(moved["cwd"], json!(destination));
    assert_eq!(
        projection(&ui, &thread).await?["messages"],
        archived["messages"]
    );
    Ok(())
}
