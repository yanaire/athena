//! Local-only fixtures. No provider process or listener, including on restart.
use super::*;
use crate::{Options, Workspace, auth, server};

mod restored_window;

fn open(root: &Path) -> Result<Workspace> {
    let work = root.join("project");
    std::fs::create_dir_all(&work)?;
    Ok(Workspace(server::open_control(
        Options::new(work, root.join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?))
}

async fn reopen(root: &Path, ui: Workspace) -> Result<Workspace> {
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    crate::test_support::reopen_workspace(former, || open(root)).await
}

async fn settings(ui: &Workspace, patch: Value) -> Result<()> {
    ui.call("server.updateSettings", json!({"patch":patch}))
        .await?;
    Ok(())
}

// The actual dispatch path inherits the selected account. No provider is started.
async fn defer(ui: &Workspace, thread: &Value) -> Result<()> {
    ui.call(
        "orchestration.dispatchCommand",
        json!({"commandId":id(),"type":"message.dispatch","threadId":thread,
            "messageId":id(),"text":"fixture","dispatchMode":{"type":"defer_start"}}),
    )
    .await?;
    Ok(())
}

async fn archive(ui: &Workspace) -> Result<()> {
    ui.call(
        "orchestration.dispatchCommand",
        json!({"commandId":id(),"type":"thread.archive",
        "threadId":ui.initial()["bootstrapThreadId"]}),
    )
    .await?;
    Ok(())
}

async fn detail(ui: &Workspace, thread: &Value) -> Result<Value> {
    ui.call(
        "orchestration.getThreadProjection",
        json!({"threadId":thread}),
    )
    .await
}

async fn project_default(ui: &Workspace, selection: &Value) -> Result<()> {
    ui.call(
        "projects.mutate",
        json!({"type":"project.update","commandId":id(),
        "projectId":ui.initial()["bootstrapProjectId"],"defaultModelSelection":selection}),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn archive_rejects_a_late_active_reorder_without_changing_the_saved_thread() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut ui = open(root.path())?;
    let thread = ui.initial()["bootstrapThreadId"].clone();
    let dispatch = "orchestration.dispatchCommand";
    let reorder = |key: &str| {
        json!({"type":"thread.active.reorder",
        "threadId":thread, "orderKey":key, "commandId":id()})
    };
    let first = reorder("a0");
    let accepted = ui.call(dispatch, first.clone()).await?;
    // Another window prepared this move before learning about the archive.
    let late = reorder("a1");
    archive(&ui).await?;
    let archived = detail(&ui, &thread).await?;
    assert!(archived["thread"]["archivedAt"].is_string());
    assert_eq!(archived["thread"]["activeOrderKey"], "a0");

    for pass in 0..2 {
        if pass == 1 {
            ui = reopen(root.path(), ui).await?;
        }
        let before = ui.0.database.shell(true)?;
        let changes = ui.revisions();
        // A received command can be replayed, but it never executes again.
        assert_eq!(ui.call(dispatch, first.clone()).await?, accepted);
        let error = ui.call(dispatch, late.clone()).await.unwrap_err();
        assert!(error.to_string().contains("archived"), "{error}");
        assert!(!changes.has_changed()?);
        assert_eq!(ui.0.database.shell(true)?, before);
        assert_eq!(detail(&ui, &thread).await?, archived);
    }

    ui.call(
        dispatch,
        json!({"type":"thread.unarchive","threadId":thread,"commandId":id()}),
    )
    .await?;
    assert_eq!(
        detail(&ui, &thread).await?["thread"]["activeOrderKey"],
        "a0"
    );
    ui.call(dispatch, reorder("a2")).await?;
    let ui = reopen(root.path(), ui).await?;
    let restored = detail(&ui, &thread).await?;
    assert!(restored["thread"]["archivedAt"].is_null());
    assert_eq!(restored["thread"]["activeOrderKey"], "a2");
    Ok(())
}

#[tokio::test]
async fn bootstrap_model_only_applies_to_new_threads() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = ui.initial()["bootstrapThreadId"].clone();
    let project = required(&ui.initial(), "bootstrapProjectId")?.to_owned();
    let saved = json!({"instanceId":"team_a","model":"same","options":{"reasoningEffort":"medium","fast":false}});
    let choice = json!({"instanceId":"team_b","model":"same","options":{"reasoningEffort":"high","fast":true}});
    let env = json!({"instanceId":"codex","model":"environment"});
    settings(
        &ui,
        json!({"providerInstances":{"team_a":{"driver":"codex"},"team_b":{"driver":"codex"}}}),
    )
    .await?;
    ui.call(
        "orchestration.dispatchCommand",
        json!({"commandId":id(),"type":"thread.model-selection.set",
        "threadId":thread,"modelSelection":saved}),
    )
    .await?;
    defer(&ui, &thread).await?;
    ui.call(
        "orchestration.dispatchCommand",
        json!({"commandId":id(),"type":"thread.stop","threadId":thread}),
    )
    .await?;
    ui.save_window_state(json!({"thread":thread}))?;
    let before = detail(&ui, &thread).await?;
    assert_eq!(before["thread"]["modelSelection"], saved);
    assert_eq!(before["runs"][0]["modelSelection"], saved);
    project_default(&ui, &json!({"instanceId":"codex","model":"legacy"})).await?;
    settings(
        &ui,
        json!({"defaultModelSelection":env,
        "providerInstances":{"team_a":{"driver":"codex","enabled":false},"team_b":{"driver":"codex"}},
        "projectSettingsOverrides":{(project.as_str()):{"defaultModelSelection":choice},
            "unrelated":{"providerInstances":{"team_b":{"enabled":false}}}},
        "providerModelPreferences":{"team_a":{"hiddenModels":["same"]}}}),
    )
    .await?;
    let ui = reopen(root.path(), ui).await?;
    assert_eq!(ui.initial()["bootstrapThreadId"], thread);
    assert_eq!(ui.initial()["bootstrapThreadCreated"], false);
    assert_eq!(detail(&ui, &thread).await?, before);
    archive(&ui).await?;
    let ui = reopen(root.path(), ui).await?;
    let fresh = ui.initial()["bootstrapThreadId"].clone();
    assert_ne!(fresh, thread);
    assert_eq!(ui.initial()["bootstrapThreadCreated"], true);
    assert_eq!(ui.0.lifecycle()[0]["payload"]["bootstrapThreadId"], fresh);
    let projection = detail(&ui, &fresh).await?;
    assert_eq!(projection["thread"]["modelSelection"], choice);
    assert_eq!(projection["thread"]["providerInstanceId"], "team_b");
    assert_eq!(projection["thread"]["runtimeMode"], "approval-required");
    assert_eq!(projection["runs"], json!([]));
    assert_eq!(
        detail(&ui, &thread).await?["thread"]["modelSelection"],
        saved
    );
    let shell = ui.call("orchestration.subscribeShell", json!({})).await?;
    assert_eq!(shell["snapshot"]["threads"][0]["modelSelection"], choice);
    defer(&ui, &fresh).await?;
    let run = detail(&ui, &fresh).await?["runs"][0].clone();
    assert_eq!(run["modelSelection"], choice);
    assert_eq!(run["providerInstanceId"], "team_b");
    Ok(())
}

#[tokio::test]
async fn bootstrap_model_ignores_legacy_defaults_after_folding() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let legacy = json!({"instanceId":"codex","model":"legacy"});
    let env = json!({"instanceId":"codex","model":"environment"});
    project_default(&ui, &legacy).await?;
    settings(&ui, json!({"defaultModelSelection":env})).await?;
    archive(&ui).await?;
    let ui = reopen(root.path(), ui).await?;
    assert_eq!(
        detail(&ui, &ui.initial()["bootstrapThreadId"]).await?["thread"]["modelSelection"],
        legacy
    );
    settings(&ui, json!({"projectSettingsFolded":true})).await?;
    archive(&ui).await?;
    let ui = reopen(root.path(), ui).await?;
    assert_eq!(
        detail(&ui, &ui.initial()["bootstrapThreadId"]).await?["thread"]["modelSelection"],
        env
    );
    Ok(())
}

#[tokio::test]
async fn bootstrap_model_does_not_replace_a_disabled_environment_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let project = ui.initial()["bootstrapProjectId"].clone();
    let choice = json!({"instanceId":"exact","model":"same"});
    settings(
        &ui,
        json!({"defaultModelSelection":choice,"providerInstances":{
            "exact":{"driver":"codex","enabled":false},"another":{"driver":"codex","enabled":true}
        }}),
    )
    .await?;
    archive(&ui).await?;
    let ui = reopen(root.path(), ui).await?;
    for info in [ui.initial(), ui.0.lifecycle()[0]["payload"].clone()] {
        assert_eq!(info["bootstrapProjectId"], project);
        assert!(info.get("bootstrapThreadId").is_none());
        assert!(info.get("bootstrapThreadCreated").is_none());
    }
    let shell = ui.call("orchestration.subscribeShell", json!({})).await?;
    assert_eq!(shell["snapshot"]["threads"], json!([]));
    settings(
        &ui,
        json!({"providerInstances":{"exact":{"driver":"codex","enabled":true}}}),
    )
    .await?;
    let ui = reopen(root.path(), ui).await?;
    assert_eq!(
        detail(&ui, &ui.initial()["bootstrapThreadId"]).await?["thread"]["modelSelection"],
        choice
    );
    Ok(())
}

#[test]
fn bootstrap_model_hidden_defaults_apply_only_within_the_chosen_instance() {
    // Upstream shared/projectSettings.test.ts #17556: keep the environment
    // model when the project selection is hidden. A user-defined slug wins.
    let project = json!({"id":"p"});
    let env = json!({"instanceId":"env","model":"env-choice"});
    let choice = json!({"instanceId":"team","model":"same"});
    let mut settings = json!({
        "defaultModelSelection":env,
        "projectSettingsOverrides":{"p":{"defaultModelSelection":choice}},
        "providerInstances":{"env":{"driver":"codex","config":{"customModels":["same"]}},
            "team":{"driver":"codex","config":{}}},
        "providerModelPreferences":{"team":{"hiddenModels":["same"]},"env":{"hiddenModels":["env-choice"]}}
    });
    let select = |s: &Value| bootstrap::model(s, &project, &Value::Null);
    assert_eq!(select(&settings), Some(env.clone()));
    for custom in [json!(["same"]), json!([{"slug":" same ","name":"custom"}])] {
        settings["providerInstances"]["team"]["config"]["customModels"] = custom;
        assert_eq!(select(&settings), Some(choice.clone()));
    }
    settings["providerInstances"]["team"]["config"]["customModels"] = json!([]);
    settings["providerModelPreferences"]["team"]["hiddenModels"] = json!(["Same"]);
    assert_eq!(select(&settings), Some(choice));
    for entry in [
        json!({"driver":"codex","enabled":false}),
        json!({"driver":"codex","config":{"enabled":false}}),
        Value::Null,
    ] {
        settings["providerInstances"]["team"] = entry;
        assert_eq!(select(&settings), Some(env.clone()));
    }
    settings["providerInstances"]["team"] = json!({"driver":"codex","enabled":true});
    settings["projectSettingsOverrides"]["p"]["providerInstances"]["team"]["enabled"] =
        json!(false);
    assert_eq!(select(&settings), Some(env.clone()));
    // A scope cannot turn on an account denied by this host.
    settings["projectSettingsOverrides"]["p"]["providerInstances"]["team"]["enabled"] = json!(true);
    settings["providerInstances"]["team"]["enabled"] = json!(false);
    assert_eq!(select(&settings), Some(env));
}

#[test]
fn bootstrap_model_preserves_the_named_instance_and_only_its_option_values() {
    let p = json!({"id":"p"});
    let base = json!({"instanceId":"codex","model":"fallback"});
    let mut s = json!({"providerInstances":{"team":{"driver":"codex"}}, "defaultModelSelection":{
        "provider":"codex","instanceId":"team","model":"same",
        "options":[{"id":"reasoningEffort","value":"high"},{"id":"fast","value":false}]}});
    assert_eq!(
        bootstrap::model(&s, &p, &base),
        Some(json!({"instanceId":"team","model":"same",
        "options":{"reasoningEffort":"high","fast":false}}))
    );
    s["defaultModelSelection"] = json!({"provider":"team","model":"legacy"});
    assert_eq!(
        bootstrap::model(&s, &p, &base),
        Some(json!({"instanceId":"team","model":"legacy"}))
    );
    for id in ["removed", "not valid", ""] {
        s["defaultModelSelection"]["instanceId"] = json!(id);
        assert_eq!(bootstrap::model(&s, &p, &base), None);
    }
    s["defaultModelSelection"] = Value::Null;
    assert_eq!(bootstrap::model(&s, &p, &base), Some(base.clone()));
    s["providerInstances"]["codex"] = json!({"driver":"codex","enabled":false});
    assert_eq!(bootstrap::model(&s, &p, &base), None);
}

// A child test isolates the managed policy singleton from other workspaces.
#[cfg(all(debug_assertions, t3_dev_policy))]
#[tokio::test]
async fn bootstrap_model_respects_managed_defaults() -> Result<()> {
    const CHILD: &str = "T3_TEST_BOOTSTRAP_MANAGED";
    let root = tempfile::tempdir()?;
    let managed = json!({"instanceId":"codex","model":"managed"});
    if std::env::var_os(CHILD).is_none() {
        let file = root.path().join("policy.json");
        std::fs::write(
            &file,
            json!({"schemaVersion":1,"organization":"Fixture",
            "settings":{"defaultModelSelection":{"value":managed,"locked":true}},
            "limits":{"providers":{"allowedDrivers":["codex"]}}})
            .to_string(),
        )?;
        let name = "db::bootstrap_tests::bootstrap_model_respects_managed_defaults";
        let output = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .env("T3CODE_DEV_MANAGED_POLICY_PATH", file)
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .output()?;
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }
    let ui = open(root.path())?;
    project_default(&ui, &json!({"instanceId":"codex","model":"legacy"})).await?;
    archive(&ui).await?;
    let ui = reopen(root.path(), ui).await?;
    let current = detail(&ui, &ui.initial()["bootstrapThreadId"]).await?;
    assert_eq!(current["thread"]["modelSelection"], managed);
    assert!(
        bootstrap::model(
            &json!({"defaultModelSelection":{"instanceId":"claudeAgent","model":"else"}}),
            &json!({"id":"p"}),
            &Value::Null
        )
        .is_none()
    );
    Ok(())
}

// Host discovery is the pre-existing fallback on a fresh Rust install. It
// is not a replacement for an explicitly selected but disabled account.
#[test]
fn bootstrap_model_keeps_a_fresh_install_default_but_honours_explicit_denials() {
    let project = json!({"id":"p"});
    let installed = json!({"instanceId":"antigravity","model":"fixture"});
    assert_eq!(
        bootstrap::model(&json!({}), &project, &installed),
        Some(installed.clone())
    );
    for setting in [
        json!({"providers":{"antigravity":{"enabled":false}}}),
        json!({"providerInstances":{"antigravity":{"driver":"antigravity","enabled":false}}}),
        json!({"projectSettingsOverrides":{"p":{"providerInstances":{"antigravity":{"enabled":false}}}}}),
    ] {
        assert_eq!(bootstrap::model(&setting, &project, &installed), None);
    }
    let saved =
        json!({"defaultModelSelection":{"instanceId":"\u{feff}codex","model":"  saved\u{feff}"}});
    assert_eq!(
        bootstrap::model(&saved, &project, &installed),
        Some(json!({"instanceId":"codex","model":"saved"}))
    );
}

#[tokio::test]
async fn project_pin_and_archive_times_survive_repeats_until_cleared() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let key = ui.initial()["bootstrapProjectId"].clone();
    let update = |mut patch: Value| {
        patch["type"] = json!("project.update");
        patch["projectId"] = key.clone();
        patch["commandId"] = json!(id());
        patch
    };
    // A previously organized project. Distinct dates avoid wall-clock assumptions.
    let pin = "2025-01-01T00:00:00Z";
    let archive = "2025-01-02T00:00:00Z";
    ui.0.database.transaction(|db, _| {
        db.execute(
            "UPDATE projects SET data=json_set(data,'$.pinnedAt',?,'$.archivedAt',?) WHERE id=?",
            (pin, archive, key.as_str().unwrap()),
        )?;
        Ok(())
    })?;
    let before = ui.0.database.shell(false)?;
    let both = || update(json!({"pinned":true,"archived":true}));
    let first = both();
    let saved = ui.call("projects.mutate", first.clone()).await?;
    let marked = ui.0.database.shell(false)?;

    // Same command ID: return the original receipt without committing another revision.
    assert_eq!(ui.call("projects.mutate", first.clone()).await?, saved);
    let mut different = first.clone();
    different["pinned"] = json!(false);
    assert!(ui.call("projects.mutate", different).await.is_err());
    assert_eq!(ui.0.database.shell(false)?, marked);
    assert_eq!(saved["pinnedAt"], pin);
    assert_eq!(saved["archivedAt"], archive);
    // Fresh ID: apply other metadata but keep both original dates.
    let again = update(json!({"pinned":true,"archived":true,"title":"Renamed"}));
    let renamed = ui.call("projects.mutate", again).await?;
    assert_eq!(renamed["title"], "Renamed");
    assert_eq!(renamed["pinnedAt"], pin);
    assert_eq!(renamed["archivedAt"], archive);
    assert_eq!(
        ui.0.database.shell(false)?["snapshotSequence"]
            .as_i64()
            .unwrap(),
        marked["snapshotSequence"].as_i64().unwrap() + 1
    );

    let ui = reopen(root.path(), ui).await?;
    assert_eq!(ui.0.database.shell(false)?["projects"][0], renamed);
    let clear_pin = ui
        .call("projects.mutate", update(json!({"pinned":false})))
        .await?;
    assert!(clear_pin["pinnedAt"].is_null());
    assert_eq!(clear_pin["archivedAt"], archive);
    let cleared = ui
        .call("projects.mutate", update(json!({"archived":false})))
        .await?;
    assert!(cleared["archivedAt"].is_null());
    assert!(cleared["pinnedAt"].is_null());
    let unmarked = ui.0.database.shell(false)?;
    // Replaying a pre-clear receipt must not re-apply its flags, even after reopening.
    assert_eq!(ui.call("projects.mutate", first).await?, saved);
    assert_eq!(ui.0.database.shell(false)?, unmarked);
    let fresh = ui.call("projects.mutate", both()).await?;
    assert_ne!(fresh["pinnedAt"], pin);
    assert_ne!(fresh["archivedAt"], archive);
    assert!(fresh["updatedAt"].is_string());
    assert_eq!(fresh["pinnedAt"], fresh["updatedAt"]);
    assert_eq!(fresh["archivedAt"], fresh["updatedAt"]);
    let ui = reopen(root.path(), ui).await?;
    let shell = ui.call("orchestration.subscribeShell", json!({})).await?;
    assert_eq!(shell["snapshot"]["projects"][0], fresh);
    assert_eq!(shell["snapshot"]["threads"], before["threads"]);
    Ok(())
}

async fn mobile_launch_fixture(root: &Path) -> Result<(Workspace, Value)> {
    let project = root.join("project");
    let profile = root.join("profile");
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(&profile)?;
    // Seed one unrelated thread so opening the offline workspace never
    // needs to query Git for a bootstrap branch. No listener or worker.
    let fields = json!({"title":"Fixture", "modelSelection":{"instanceId":"codex","model":"fixture"},
        "runtimeMode":"approval-required", "interactionMode":"default"});
    {
        let roots = Roots::new(&project, &[], &profile)?;
        let seed = Database::open(&profile, &roots, &Value::Null, None, false)?;
        let project_id = seed.initial["bootstrapProjectId"].as_str().unwrap();
        let other = Projection::new(&id(), project_id, &fields)?;
        seed.transaction(|db, _| other.insert(db))?;
    }
    // Only a database, not a host, owned the temporary lock above.
    let ui = crate::test_support::reopen_workspace(Default::default(), || open(root)).await?;
    let thread = id();
    let command = id();
    let message = id();
    let mut request = fields;
    request["creationSource"] = json!("mobile");
    request["projectId"] = ui.initial()["bootstrapProjectId"].clone();
    request["threadId"] = json!(thread);
    request["commandId"] = json!(command);
    request["workspaceStrategy"] = json!({"type":"root"});
    request["initialMessage"] =
        json!({"messageId":message, "text":"표를 정리해 줘", "attachments":[]});

    Ok((ui, request))
}

#[tokio::test]
async fn lost_mobile_launch_reply_replays_one_saved_message_and_run() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ui, mut request) = mobile_launch_fixture(root.path()).await?;
    let project = root.path().join("project");
    let path_a = project.join("worktree-a");
    let path_b = project.join("worktree-b");
    for dir in [&path_a, &path_b] {
        std::fs::create_dir_all(dir)?;
    }
    let db = &ui.0.database;
    let thread = required(&request, "threadId")?.to_owned();
    let command = required(&request, "commandId")?.to_owned();
    let message = required(&request["initialMessage"], "messageId")?.to_owned();
    let method = "orchestration.launchThread";
    request["workspaceStrategy"] = json!({"type":"existing_worktree", "worktreePath":path_a});
    let initial = *ui.revisions().borrow();
    // The server committed, but the caller never received the reply.
    drop(ui.call(method, request.clone()).await?);
    let saved = db.detail(&thread)?;
    assert_eq!(saved["snapshotSequence"], initial + 1);
    let p = &saved["projection"];
    assert_eq!(p["thread"]["worktreePath"], json!(path_a));
    assert_eq!(p["messages"][0]["creationSource"], "mobile");
    assert_eq!(p["messages"].as_array().unwrap().len(), 1);
    assert_eq!(p["messages"][0]["id"], message);
    assert_eq!(p["messages"][0]["text"], "표를 정리해 줘");
    assert_eq!(p["runs"].as_array().unwrap().len(), 1);
    let run = p["runs"][0]["id"].as_str().unwrap();
    assert_eq!(p["runs"][0]["userMessageId"], message);
    assert_eq!(p["messages"][0]["runId"], run);
    assert!(p["runs"][0]["startedAt"].is_null());

    let replay = ui.call(method, request.clone()).await?;
    assert_eq!(replay["threadId"], thread);
    assert_eq!(replay["sequence"], saved["snapshotSequence"]);
    assert_eq!(replay["projection"], *p);

    let mut edited = request.clone();
    edited["initialMessage"]["text"] = json!("그래프로 보여줘");
    let mut source = request.clone();
    source["creationSource"] = json!("web");
    let mut nested = request.clone();
    nested["initialMessage"]["creationSource"] = json!("mobile");
    let mut moved = request;
    moved["workspaceStrategy"]["worktreePath"] = json!(path_b);
    for changed in [edited, moved, source, nested] {
        let error = ui.call(method, changed).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Command ID was already used with different arguments"
        );
    }
    assert_eq!(db.detail(&thread)?, saved);
    db.read(|conn| {
        let counts = conn.query_row(
            "SELECT (SELECT count(*) FROM threads), (SELECT count(*) FROM receipts),
                (SELECT count(*) FROM outbox), (SELECT count(*) FROM receipts WHERE id=?1),
                (SELECT count(*) FROM outbox WHERE thread=?2 AND run=?3 AND started=0
                    AND body->'strategy'->>'worktreePath'=?4)",
            params![command, thread, run, path_a.to_str().unwrap()],
            |row| {
                Ok([
                    row.get::<_, i64>(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ])
            },
        )?;
        assert_eq!(counts, [2, 1, 1, 1, 1]); // Including the unrelated fixture.
        Ok(())
    })
}

#[tokio::test]
async fn mobile_first_launch_keeps_origin_without_overriding_nested_metadata() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ui, mut request) = mobile_launch_fixture(root.path()).await?;
    let method = "orchestration.launchThread";
    let thread = required(&request, "threadId")?.to_owned();
    let revision = *ui.revisions().borrow();
    let mut guest = request.clone();
    guest["initialMessage"]["guestMessageId"] = json!(id());
    let error = ui.call(method, guest).await.unwrap_err();
    assert_eq!(error.to_string(), "Only the owner can send guest messages");
    assert_eq!(*ui.revisions().borrow(), revision);
    assert!(ui.0.database.detail(&thread).is_err());

    // The original mobile client sends only the top-level origin.
    request["title"] = request["initialMessage"]["text"].clone();
    request["generateTitle"] = json!(true);
    let saved = ui.call(method, request.clone()).await?;
    let p = &saved["projection"];
    assert_eq!(p["thread"]["id"], thread);
    assert_eq!(p["visibleTurnItems"][0]["sourceThreadId"], thread);
    assert_eq!(p["visibleTurnItems"][0]["item"], p["turnItems"][0]);
    for row in [&p["thread"], &p["messages"][0], &p["turnItems"][0]] {
        assert_eq!(row["createdBy"], "user");
        assert_eq!(row["creationSource"], "mobile");
    }
    let ui = reopen(root.path(), ui).await?;
    assert_eq!(ui.call(method, request.clone()).await?, saved);
    assert_eq!(ui.0.database.detail(&thread)?["projection"], *p);
    assert_eq!(*ui.revisions().borrow(), revision + 1);

    let attachment =
        json!({"id":id(),"type":"file","name":"note.txt","mimeType":"text/plain","sizeBytes":2});
    ui.0.save_attachment(&attachment, b"ok")?;
    let context = json!({"version":1,"records":[{"version":1,"kind":"environment","contextId":"env-1","label":"랩","environmentId":"fixture"}]});
    for nested in [false, true] {
        let mut next = request.clone();
        next["commandId"] = json!(id());
        next["threadId"] = json!(id());
        next["initialMessage"] = json!({"messageId":id(),"text":"[랩](t3-context://v1/environment/env-1) 메모",
            "attachments":[attachment],"context":context});
        if nested {
            // This is a Rust extension outside the original mobile wire shape.
            next["initialMessage"]["creationSource"] = json!("web");
        }
        let result = ui.call(method, next.clone()).await?;
        assert_eq!(ui.call(method, next).await?, result);
        let q = &result["projection"];
        assert_eq!(q["thread"]["creationSource"], "mobile");
        for row in [
            &q["messages"][0],
            &q["turnItems"][0],
            &q["visibleTurnItems"][0]["item"],
        ] {
            assert_eq!(row["creationSource"], if nested { "web" } else { "mobile" });
            assert_eq!(row["context"], context);
            assert_eq!(row["attachments"], json!([attachment]));
        }
    }
    Ok(())
}

#[test]
fn mobile_launch_still_requires_operate_permission() -> Result<()> {
    let issued = time::OffsetDateTime::now_utc();
    for (permission, expired, allowed) in [
        ("orchestration:read", false, false),
        ("orchestration:operate", true, false),
        ("orchestration:operate", false, true),
    ] {
        let expires = if expired {
            issued
        } else {
            issued + time::Duration::hours(1)
        };
        let session: auth::Session = serde_json::from_value(json!({"id":id(),"subject":"fixture",
            "method":"browser-session-cookie","permissions":[permission],"issued":issued,
            "expires":expires,"client":{}}))?;
        let result = session.authorize("orchestration.launchThread");
        assert_eq!(result.is_ok(), allowed);
        if let Err(error) = result {
            assert_eq!(error["requiredPermission"], "orchestration:operate");
        }
    }
    Ok(())
}

#[tokio::test]
async fn mobile_launch_replays_the_original_receipt_without_relabeling_saved_rows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ui, request) = mobile_launch_fixture(root.path()).await?;
    let method = "orchestration.launchThread";
    let thread = required(&request, "threadId")?;
    // Recreate the prior commit: the thread already said mobile, but only
    // initialMessage was passed to enqueue, so its origin defaulted to web.
    let db = &ui.0.database;
    let legacy = db.command(method, &request, |conn, sequence| {
        let mut old = Projection::new(thread, required(&request, "projectId")?, &request)?;
        old.insert(conn)?;
        old.enqueue(
            conn,
            &request["initialMessage"],
            &request["workspaceStrategy"],
        )?;
        old.save(conn)?;
        Ok(json!({"sequence":sequence,"threadId":thread,"resumed":false,"projection":old.0}))
    })?;
    assert_eq!(legacy["projection"]["thread"]["creationSource"], "mobile");
    assert_eq!(legacy["projection"]["messages"][0]["creationSource"], "web");
    let before = db.detail(thread)?;
    assert_eq!(ui.call(method, request.clone()).await?, legacy);
    assert_eq!(db.detail(thread)?, before);
    Ok(())
}
