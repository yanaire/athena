use rusqlite::Connection;
use serde_json::json;
use std::fs;
use t3_server::{NativeHost, Options};
use tempfile::tempdir;

#[tokio::test]
async fn desktop_selection_and_drafts_survive_restart_but_do_not_grant_rpc_access() {
    let temp = tempdir().unwrap();
    let state = temp.path().join("data");
    let first = NativeHost::default_project(&state).unwrap();
    let project = temp.path().join("other");
    fs::create_dir(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let file = project.join("demo.txt");
    fs::write(&file, "한글").unwrap();
    let options = Options::new(first.clone(), state.clone());
    let host = NativeHost::start(options.clone()).await.unwrap();
    let ui = host.workspace();
    let read = json!({"cwd":project,"relativePath":"demo.txt"});
    assert!(ui.call("projects.readFile", read.clone()).await.is_err());
    let other = ui.open_folder(project.clone()).await.unwrap();
    let new_thread = json!({"commandId":"launch","threadId":"one","projectId":other["projectId"],"title":"Original",
        "creationSource":"web","modelSelection":{"instanceId":"codex","model":"test"},
        "runtimeMode":"approval-required","interactionMode":"default","workspaceStrategy":{"type":"root"}});
    ui.call("orchestration.launchThread", new_thread.clone())
        .await
        .unwrap();
    let mut second = new_thread;
    second["commandId"] = json!("launch-two");
    second["threadId"] = json!("two");
    ui.call("orchestration.launchThread", second).await.unwrap();
    let revision = ui.call("projects.readFile", read.clone()).await.unwrap()["revision"].clone();
    fs::write(&file, "external edit").unwrap();
    let save = json!({"cwd":project,"relativePath":"demo.txt","contents":"stale","expectedRevision":revision});
    assert!(ui.call("projects.writeFile", save).await.is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "external edit");
    let window =
        json!({"cwd":project,"thread":"one","drafts":{"one":{"text":"안녕 🌏","attachments":[]}}});
    ui.save_window_state(window.clone()).unwrap();
    assert!(NativeHost::start(options.clone()).await.is_err());
    drop(ui);
    host.stop().await.unwrap();
    assert_eq!(NativeHost::default_project(&state).unwrap(), project);
    let desktop = NativeHost::start(Options::new(project.clone(), state.clone()))
        .await
        .unwrap();
    assert_eq!(desktop.workspace().initial()["bootstrapThreadId"], "one");
    assert_eq!(desktop.workspace().window_state().unwrap(), window);

    // The same selection must stay saved without being entered automatically
    // if its project was archived while this window was closed.
    let id = other["projectId"].as_str().unwrap();
    let mark = |command: &str, archived: bool| {
        json!({
            "type":"project.update","commandId":command,"projectId":id,"archived":archived
        })
    };
    let archive = desktop
        .workspace()
        .call("projects.mutate", mark("archive-window", true))
        .await
        .unwrap();
    assert!(archive["archivedAt"].is_string());
    desktop.stop().await.unwrap();
    let counts = || {
        let db = Connection::open_with_flags(
            state.join("t3-code.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        db.query_row(
            "SELECT count(*), (SELECT count(*) FROM outbox) FROM threads WHERE project=?1",
            [id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap()
    };
    let before = counts();
    assert!(before.0 >= 2);
    let held = NativeHost::restore_window(state.clone(), vec![])
        .await
        .unwrap();
    let waiting = held.workspace();
    let info = waiting.initial();
    assert_eq!(info["bootstrapProjectId"], id);
    assert!(info.get("bootstrapThreadId").is_none());
    assert_eq!(waiting.window_state().unwrap(), window);
    assert!(waiting.retain_deferred_selection(id, &window));
    assert!(!waiting.retain_deferred_selection("unrelated", &window));
    drop(waiting);
    held.stop().await.unwrap();
    assert_eq!(counts(), before);

    // Opening the folder explicitly is not an automatic window restore.
    let explicit = NativeHost::start(Options::new(project.clone(), state.clone()))
        .await
        .unwrap();
    let current = explicit.workspace();
    assert_eq!(current.initial()["bootstrapThreadId"], "one");
    assert!(!current.retain_deferred_selection(id, &window));
    let unarchive = current
        .call("projects.mutate", mark("restore-window", false))
        .await
        .unwrap();
    assert!(unarchive["archivedAt"].is_null());
    drop(current);
    explicit.stop().await.unwrap();
    let restored = NativeHost::restore_window(state.clone(), vec![])
        .await
        .unwrap();
    assert_eq!(restored.workspace().initial()["bootstrapThreadId"], "one");
    assert_eq!(restored.workspace().window_state().unwrap(), window);
    restored.stop().await.unwrap();
    assert_eq!(counts(), before);
    let local = t3_server::start(options).await.unwrap();
    assert!(
        local
            .workspace()
            .call("projects.readFile", read)
            .await
            .is_err()
    );
    local.stop().await.unwrap();
}

fn snapshot(source: &std::path::Path, root: &std::path::Path) {
    let conn = Connection::open(source).unwrap();
    conn.execute_batch("CREATE TABLE projection_projects(project_id,title,workspace_root,deleted_at,updated_at);
        CREATE TABLE orchestration_v2_projection_threads(thread_id,project_id,payload_json,deleted_at,created_at);").unwrap();
    conn.execute(
        "INSERT INTO projection_projects VALUES('p','From T3',?,NULL,0)",
        [root.to_str().unwrap()],
    )
    .unwrap();
    let thread = json!({"id":"a","title":"Recovered","projectId":"p","runtimeMode":"full-access",
        "activeProviderThreadId":"s","updatedAt":"2026-01-01T00:00:00Z","deletedAt":null});
    conn.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES('a','p',?,NULL,0)",
        [thread.to_string()],
    )
    .unwrap();
    for name in [
        "runs",
        "run_attempts",
        "nodes",
        "subagents",
        "provider_sessions",
        "provider_threads",
        "provider_turns",
        "runtime_requests",
        "messages",
        "plans",
        "turn_items",
        "checkpoint_scopes",
        "checkpoints",
        "context_handoffs",
        "context_transfers",
    ] {
        conn.execute_batch(&format!("CREATE TABLE orchestration_v2_projection_{name}(thread_id,payload_json,source_thread_id,target_thread_id)")).unwrap();
    }
    for (table, item) in [
        (
            "messages",
            json!({"id":"m","role":"user","text":"기존 기록","streaming":true}),
        ),
        (
            "runs",
            json!({"id":"r","status":"running","completedAt":null}),
        ),
        ("runtime_requests", json!({"id":"q","status":"pending"})),
    ] {
        conn.execute(
            &format!("INSERT INTO orchestration_v2_projection_{table} VALUES('a',?,NULL,NULL)"),
            [item.to_string()],
        )
        .unwrap();
    }
}

#[tokio::test]
async fn snapshot_import_is_atomic_read_only_and_detaches_active_sessions() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let source = base.join("source.sqlite");
    let root = base.join("project");
    fs::create_dir(&root).unwrap();
    snapshot(&source, &root);
    let original = fs::read(&source).unwrap();
    let mut options = Options::new(base.clone(), base.join("new"));
    options.import_t3 = Some(source.clone());
    assert!(NativeHost::start(options.clone()).await.is_err());
    options.project = root;
    let service = NativeHost::start(options.clone()).await.unwrap();
    let value = service
        .workspace()
        .call("orchestration.getThreadProjection", json!({"threadId":"a"}))
        .await
        .unwrap();
    assert_eq!(value["thread"]["runtimeMode"], "approval-required");
    assert!(value["thread"]["activeProviderThreadId"].is_null());
    assert_eq!(value["runs"][0]["status"], "interrupted");
    assert_eq!(value["runtimeRequests"][0]["status"], "cancelled");
    assert_eq!(value["messages"][0]["text"], "기존 기록");
    assert_eq!(value["messages"][0]["streaming"], false);
    service.stop().await.unwrap();
    assert!(NativeHost::start(options.clone()).await.is_err());
    options.import_t3 = None;
    let restarted = NativeHost::start(options).await.unwrap();
    assert_eq!(restarted.workspace().initial()["bootstrapThreadId"], "a");
    restarted.stop().await.unwrap();
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[tokio::test]
async fn protected_profiles_are_rejected_before_any_child_is_created() {
    let temp = tempdir().unwrap();
    fs::write(temp.path().join("statev2.sqlite"), "existing").unwrap();
    assert!(NativeHost::default_project(temp.path()).is_err());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn deferred_turn_receipts_hold_cancel_and_avoid_duplicate_messages() {
    let temp = tempdir().unwrap();
    let service = NativeHost::start(Options::new(temp.path().into(), temp.path().join("state")))
        .await
        .unwrap();
    let ui = service.workspace();
    let thread = &ui.initial()["bootstrapThreadId"];
    let dispatch = json!({"type":"message.dispatch","threadId":thread,"commandId":"new","messageId":"msg",
        "text":"don't execute","dispatchMode":{"type":"defer_start"}});
    let first = ui
        .call("orchestration.dispatchCommand", dispatch.clone())
        .await
        .unwrap();
    assert_eq!(
        ui.call("orchestration.dispatchCommand", dispatch.clone())
            .await
            .unwrap(),
        first
    );
    let mut changed = dispatch;
    changed["text"] = json!("different");
    assert!(
        ui.call("orchestration.dispatchCommand", changed)
            .await
            .is_err()
    );
    let detail = || {
        ui.call(
            "orchestration.getThreadProjection",
            json!({"threadId":thread}),
        )
    };
    let before = detail().await.unwrap();
    assert_eq!(before["messages"].as_array().unwrap().len(), 1);
    assert_eq!(before["runs"][0]["queueHeld"], true);
    ui.call(
        "orchestration.dispatchCommand",
        json!({"type":"queued-run.cancel","threadId":thread,
        "runId":before["runs"][0]["id"],"commandId":"cancel"}),
    )
    .await
    .unwrap();
    assert_eq!(detail().await.unwrap()["runs"][0]["status"], "cancelled");
    drop(ui);
    service.stop().await.unwrap();
}

#[tokio::test]
async fn scratch_promotion_and_reassignment_keep_files_and_projection_together() {
    let tmp = tempdir().unwrap();
    let folder = tmp.path().canonicalize().unwrap();
    let project = folder.join("project");
    fs::create_dir(&project).unwrap();
    let service = NativeHost::start(Options::new(project.clone(), folder.join("profile")))
        .await
        .unwrap();
    let ui = service.workspace();
    let thread = &ui.initial()["bootstrapThreadId"];
    let old = &ui.initial()["bootstrapProjectId"];
    let moved = ui
        .call(
            "threads.moveWorkspace",
            json!({"threadId":thread,"target":{"type":"scratch"}}),
        )
        .await
        .unwrap();
    let scratch = std::path::Path::new(moved["cwd"].as_str().unwrap());
    assert_eq!(scratch.parent().unwrap(), folder.join("profile/scratch"));
    fs::write(scratch.join("keep.txt"), "notes").unwrap();
    let promoted = ui
        .call("projects.createFromThread", json!({"threadId":thread}))
        .await
        .unwrap();
    let detail = ui
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":thread}),
        )
        .await
        .unwrap();
    assert_eq!(detail["thread"]["projectId"], promoted["projectId"]);
    assert!(detail["thread"]["worktreePath"].is_null());
    let back = ui
        .call(
            "threads.moveWorkspace",
            json!({"threadId":thread,"target":{"type":"project","projectId":old}}),
        )
        .await
        .unwrap();
    assert_eq!(back["cwd"], json!(project));
    assert_eq!(
        fs::read_to_string(scratch.join("keep.txt")).unwrap(),
        "notes"
    );
    service.stop().await.unwrap();
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[tokio::test]
async fn git_actions_preserve_other_index_entries_and_push_only_to_the_test_remote() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cwd = root.join("working");
    let bare = root.join("test.git");
    fs::create_dir(&cwd).unwrap();
    git(&root, &["init", "--bare", "-q", bare.to_str().unwrap()]);
    git(&cwd, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("core.hooksPath", "/dev/null"),
        ("user.email", "test@example.invalid"),
        ("user.name", "Tester"),
        ("commit.gpgSign", "false"),
        ("push.gpgSign", "false"),
    ] {
        git(&cwd, &["config", key, value]);
    }
    git(&cwd, &["remote", "add", "origin", bare.to_str().unwrap()]);
    fs::write(cwd.join("keep"), "initial").unwrap();
    fs::write(cwd.join("gone"), "old").unwrap();
    git(&cwd, &["add", "."]);
    git(&cwd, &["commit", "-q", "-m", "first"]);
    fs::write(cwd.join("keep"), "staged").unwrap();
    git(&cwd, &["add", "keep"]);
    fs::write(cwd.join("keep"), "unstaged").unwrap();
    fs::write(cwd.join("새 파일 1"), "added").unwrap();
    fs::remove_file(cwd.join("gone")).unwrap();
    let service = NativeHost::start(Options::new(cwd.clone(), root.join("profile")))
        .await
        .unwrap();
    let ui = service.workspace();
    let input = json!({"action":"commit_push","actionId":"first","expectedBranch":"main","cwd":cwd,
        "commitMessage":"feat: add the file","filePaths":["새 파일 1","gone"]});
    let mut stale = input.clone();
    stale["expectedBranch"] = json!("other");
    assert!(ui.call("git.runStackedAction", stale).await.is_err());
    let result = ui
        .call("git.runStackedAction", input.clone())
        .await
        .unwrap();
    assert_eq!(result["push"]["status"], "pushed");
    assert_eq!(
        ui.call("git.runStackedAction", input).await.unwrap(),
        result
    );
    assert_eq!(git(&cwd, &["show", "HEAD:keep"]), "initial");
    assert_eq!(git(&cwd, &["show", ":keep"]), "staged");
    assert_eq!(fs::read_to_string(cwd.join("keep")).unwrap(), "unstaged");
    assert_eq!(git(&bare, &["show", "main:새 파일 1"]), "added");
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "2");
    assert_eq!(git(&cwd, &["status", "--porcelain"]).trim_end(), "MM keep");
    fs::write(cwd.join("fresh"), "kept").unwrap();
    git(&cwd, &["config", "user.email", ""]);
    git(&cwd, &["config", "user.name", ""]);
    let fail = json!({"action":"commit","actionId":"second","expectedBranch":"main","cwd":cwd,"filePaths":["fresh"]});
    assert!(ui.call("git.runStackedAction", fail).await.is_err());
    assert_eq!(git(&cwd, &["show", ":keep"]), "staged");
    assert_eq!(
        git(&cwd, &["status", "--porcelain"]).trim_end(),
        "MM keep\n?? fresh"
    );
    service.stop().await.unwrap();
}

#[tokio::test]
async fn desktop_listener_explicit_pair_and_pause_cancel_open_sockets() {
    use futures_util::StreamExt;
    let temp = tempdir().unwrap();
    let state = temp.path().join("profile");
    let project = NativeHost::default_project(&state).unwrap();
    let host = NativeHost::start(Options::new(project, state))
        .await
        .unwrap();
    let ui = host.workspace();
    assert!(ui.call("desktop.listener", json!({})).await.unwrap()["origin"].is_null());
    let address = ui
        .call("desktop.listener", json!({"enabled":true}))
        .await
        .unwrap();
    let base = address["origin"].as_str().unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let code = ui
        .call(
            "desktop.access.pairing-token",
            json!({"scopes":["orchestration:read"]}),
        )
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let login = client
        .post(format!("{base}/api/auth/browser-session"))
        .json(&json!({"credential":code["credential"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let response = client
        .post(format!("{base}/api/auth/websocket-ticket/rpc"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    let (mut socket, _) = tokio_tungstenite::connect_async(format!(
        "{}/ws?orchestrationProtocol=2&wsTicket={}",
        base.replace("http:", "ws:"),
        response["ticket"].as_str().unwrap()
    ))
    .await
    .unwrap();
    let state = ui.call("desktop.access.list", json!({})).await.unwrap();
    assert_eq!(
        state["payload"]["clientSessions"][0]["permissions"],
        json!(["orchestration:read"])
    );
    assert!(
        ui.call("desktop.listener", json!({"enabled":false}))
            .await
            .unwrap()["origin"]
            .is_null()
    );
    let end = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
        .await
        .unwrap();
    assert!(!matches!(
        end,
        Some(Ok(tokio_tungstenite::tungstenite::Message::Text(_)))
    ));
    assert!(
        client
            .get(format!("{base}/api/auth/session"))
            .send()
            .await
            .is_err()
    );
    host.stop().await.unwrap();
}
