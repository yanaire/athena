use super::*;
use crate::{Options, Workspace, auth, server};

fn ids<'a>(page: &'a Value, rows: &str, key: &str) -> Vec<&'a str> {
    page[rows]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[key].as_str().unwrap())
        .collect()
}

async fn check(ui: &Workspace, scope: Value, limit: u32, expected: &[&str]) -> Result<()> {
    for (query, titles_only) in [("대화 제목", true), ("기록 본문", false)] {
        let page = ui
            .call(
                "orchestration.searchThreads",
                json!({"query":query,"titlesOnly":titles_only,"projectIds":scope,"limit":limit}),
            )
            .await?;
        assert_eq!(ids(&page, "threads", "id"), expected, "{query}");
        let matching: &[&str] = if titles_only { &[] } else { expected };
        assert_eq!(ids(&page, "matches", "threadId"), matching, "{query}");
    }
    Ok(())
}

#[tokio::test]
async fn archived_chats_leave_global_search_but_reappear_after_restore() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    let other = root.join("other");
    std::fs::create_dir_all(&other)?;
    let open = || {
        server::open_control(
            Options::new(root.clone(), dir.path().join("profile")),
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    let reopen = |ui: Workspace| async move {
        let former = std::sync::Arc::downgrade(&ui.0);
        drop(ui);
        crate::test_support::reopen_workspace(former, open).await
    };
    let mut ui = open()?;
    let project = required(&ui.initial(), "bootstrapProjectId")?.to_owned();
    let scope = json!([project]);

    // Local saved conversations only; no turns, service or provider calls.
    ui.0.database.transaction(|db, _| {
        insert_project(db, "second", &other, None)?;
        for (thread, owner, at) in [
            ("newest", project.as_str(), "2025-01-03T00:00:00Z"),
            ("older", project.as_str(), "2025-01-02T00:00:00Z"),
            ("separate", "second", "2025-01-01T00:00:00Z"),
        ] {
            let mut p = Projection::new(thread, owner, &json!({
                "title": format!("대화 제목 {thread}"), "runtimeMode": "approval-required",
                "interactionMode": "default", "modelSelection": {"instanceId":"codex","model":"offline"}
            }))?;
            p.0["thread"]["updatedAt"] = json!(at);
            p.0["messages"] = json!([{"id": format!("m-{thread}"), "threadId": thread,
                "role": "user", "text": format!("기록 본문 {thread}"), "createdAt": at}]);
            p.insert(db)?;
        }
        Ok(())
    })?;
    check(&ui, scope.clone(), 10, &["newest", "older"]).await?;
    let command = |kind: &str| json!({"type":kind,"commandId":id(),"threadId":"newest"});
    ui.call("orchestration.dispatchCommand", command("thread.archive"))
        .await?;
    for pass in 0..2 {
        if pass == 1 {
            ui = reopen(ui).await?;
        }
        // The archived row was newest: filtering after the limit would give an empty first page.
        check(&ui, scope.clone(), 1, &["older"]).await?;
        check(&ui, Value::Null, 10, &["older", "separate"]).await?;
        check(&ui, json!(["second"]), 10, &["separate"]).await?;
        let archive = ui
            .call("orchestration.getArchivedShellSnapshot", json!({}))
            .await?;
        assert_eq!(ids(&archive, "threads", "id"), ["newest"]);
    }
    ui.call("orchestration.dispatchCommand", command("thread.unarchive"))
        .await?;
    check(&ui, scope.clone(), 10, &["newest", "older"]).await?;
    let ui = reopen(ui).await?;
    check(&ui, scope, 10, &["newest", "older"]).await?;
    let archive = ui
        .call("orchestration.getArchivedShellSnapshot", json!({}))
        .await?;
    assert!(ids(&archive, "threads", "id").is_empty());
    let detail = ui
        .call(
            "orchestration.getThreadProjection",
            json!({"threadId":"newest"}),
        )
        .await?;
    assert_eq!(detail["messages"][0]["text"], "기록 본문 newest");
    Ok(())
}

#[tokio::test]
async fn global_search_filters_nested_and_departed_threads_before_limiting_hits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    let other = root.join("other");
    std::fs::create_dir_all(&other)?;
    let open = |profile: &str| {
        server::open_control(
            Options::new(root.clone(), dir.path().join(profile)),
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    let ui = open("first")?;
    let isolated = open("second")?;
    assert_ne!(ui.0.database.environment, isolated.0.database.environment);
    let project = required(&ui.initial(), "bootstrapProjectId")?.to_owned();
    let scope = json!([project]);
    // Historical rows only: no work is submitted to a provider, workflow or peer.
    ui.0.database.transaction(|db, _| {
        insert_project(db, "second", &other, None)?;
        let fork = json!({"rootThreadId":"visible","parentThreadId":"visible",
            "relationshipToParent":"fork"});
        let mut child = fork.clone();
        child["relationshipToParent"] = json!("subagent");
        let mut side = fork.clone();
        side["sideChat"] = json!(true);
        let handoff = |state: &str| {
            let mut event = json!({"state":state,"handoffId":format!("move-{state}"),
                "environmentId":"other","label":"other"});
            match state {
                "departed" => event["threadId"] = json!("elsewhere"),
                "failed" => event["lastError"] = json!("offline"),
                _ => {}
            }
            json!({"handoff":event})
        };
        let delegate = json!({"environmentId":"other","threadId":"origin","title":"other"});
        let step = json!({"workflowStep":true, "parentThreadId":null,
            "relationshipToParent":null,"rootThreadId":"step"});
        for (name, minute, extra) in [
            ("peer", 35, json!({})),
            (
                "deleted",
                30,
                json!({"deletedAt":"2026-09-27T00:31:00.000Z"}),
            ),
            (
                "archived",
                29,
                json!({"archivedAt":"2026-09-27T00:30:00.000Z"}),
            ),
            ("agent", 28, json!({"lineage":child})),
            ("side", 27, json!({"lineage":side})),
            ("remote", 26, json!({"delegatedFrom":delegate})),
            ("step", 25, json!({"lineage":step})),
            ("old", 24, handoff("departed")),
            ("visible", 15, json!({})),
            ("fork", 10, json!({"lineage":fork})),
            ("pending", 9, handoff("pending")),
            ("departing", 8, handoff("departing")),
            ("failed", 7, handoff("failed")),
        ] {
            let owner = if name == "peer" {
                "second"
            } else {
                project.as_str()
            };
            let time = format!("2026-09-27T00:{minute:02}:00.000Z");
            let mut p = Projection::new(
                name,
                owner,
                &json!({"title":format!("대화 제목 {name}"),
                "runtimeMode":"approval-required","interactionMode":"default",
                "modelSelection":{"instanceId":"codex","model":"offline"}}),
            )?;
            let thread = &mut p.0["thread"];
            thread["updatedAt"] = json!(time);
            thread
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            p.0["messages"] = json!([{"id":format!("m-{name}"),"threadId":name,
                "role":"assistant","text":format!("기록 본문 {name}"),"createdAt":time,
                "updatedAt":time,"streaming":false}]);
            if name == "visible" {
                p.0["runs"] = json!([{"id":"running","threadId":name,"status":"running",
                    "requestedAt":time,"startedAt":time,"completedAt":null}]);
            }
            p.insert(db)?;
        }
        Ok(())
    })?;
    let before = ui.0.database.shell(false)?;
    let changes = ui.revisions();
    let listed = ["visible", "fork", "pending", "departing", "failed"];
    check(&ui, scope.clone(), 1, &["visible"]).await?;
    check(&ui, scope, 20, &listed).await?;
    check(&ui, json!(["second"]), 20, &["peer"]).await?;
    check(&ui, json!([]), 20, &[]).await?;
    check(
        &ui,
        Value::Null,
        20,
        &["peer", "visible", "fork", "pending", "departing", "failed"],
    )
    .await?;
    check(&isolated, Value::Null, 20, &[]).await?;

    let rpc = "orchestration.searchThreads";
    assert!(ui.call(rpc, json!({"query":"  "})).await.is_err());
    let empty = ui.call(rpc, json!({"query":"존재하지 않는 문구"})).await?;
    assert!(ids(&empty, "threads", "id").is_empty());
    assert!(ids(&empty, "matches", "threadId").is_empty());
    assert_eq!(empty["snapshotSequence"], before["snapshotSequence"]);

    // Check the pre-existing DB entry point without invoking an MCP tool.
    let unchanged = ui.0.database.search_threads(&json!({
        "query":"기록 본문", "projectIds":[project], "limit":1
    }))?;
    assert_eq!(ids(&unchanged, "threads", "id"), ["agent"]);

    // Global filtering must not remove nested work from its own local history.
    let family = ui
        .call(
            "orchestration.getThreadFamily",
            json!({"threadId":"visible"}),
        )
        .await?;
    let mut family_ids = ids(&family, "threads", "id");
    family_ids.sort_unstable();
    assert_eq!(family_ids, ["agent", "fork", "side", "visible"]);
    let visible = family["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "visible")
        .unwrap();
    assert_eq!(visible["activeRunId"], "running");
    for name in ["agent", "side", "remote", "step", "old"] {
        let detail = ui
            .call(
                "orchestration.getThreadProjection",
                json!({"threadId":name}),
            )
            .await?;
        assert_eq!(detail["messages"][0]["text"], format!("기록 본문 {name}"));
        let local = ui
            .call(
                "orchestration.searchThread",
                json!({"threadId":name,"query":"기록 본문"}),
            )
            .await?;
        assert_eq!(local["totalMatches"], 1);
    }
    assert!(!changes.has_changed()?);
    assert_eq!(ui.0.database.shell(false)?, before);
    Ok(())
}

#[tokio::test]
async fn global_search_waits_for_final_text_but_keeps_the_rest_of_the_conversation() -> Result<()> {
    for interrupt in [false, true] {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root)?;
        let open = || {
            server::open_control(
                Options::new(root.clone(), dir.path().join("profile")),
                String::new(),
                &auth::secret(),
                0,
                Default::default(),
            )
            .map(Workspace)
        };
        let ui = open()?;
        let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
        let write = |text: &str, streaming: bool| {
            ui.0.database.transaction(|db, _| {
                let mut p = Projection::load(db, &thread)?;
                p.assistant("run", "answer", text, streaming)?;
                p.save(db)
            })
        };

        // Local projection only. No provider, scheduled task, or worker is started.
        ui.0.database.transaction(|db, _| {
            let mut p = Projection::load(db, &thread)?;
            let time = now();
            p.0["thread"]["title"] = json!("Galaxy title");
            p.add(
                "runs",
                json!({"id":"run","ordinal":2,"threadId":thread,"rootNodeId":"node",
                "status":"running","requestedAt":time,"startedAt":time,"completedAt":null}),
            );
            p.add(
                "nodes",
                json!({
                    "id":"node","runId":"run","threadId":thread,"status":"running"
                }),
            );
            for (id, role, author, text) in [
                ("original", "assistant", "agent", "Galaxy baseline"),
                ("normal", "user", "user", "Question"),
                ("scheduled", "user", "system", "Schedule"),
            ] {
                let mut message = json!({"id":id,"role":role,"threadId":thread,
                    "createdBy":author,"text":text,"createdAt":time,
                    "updatedAt":time,"streaming":false});
                if id == "scheduled" {
                    message["scheduledTaskId"] = json!("fixture");
                }
                p.add("messages", message);
            }
            p.save(db)
        })?;
        let rpc = "orchestration.searchThreads";
        write("Galaxy passage", true)?;
        let changes = ui.revisions();
        let page = |term: &str| ui.call(rpc, json!({"query":term,"limit":1}));
        let partial = page("passage").await?;
        assert!(ids(&partial, "threads", "id").is_empty());
        assert!(ids(&partial, "matches", "messageId").is_empty());
        for (query, expected) in [
            ("Galaxy", "original"),
            ("Question", "normal"),
            ("Schedule", "scheduled"),
        ] {
            assert_eq!(ids(&page(query).await?, "matches", "messageId"), [expected]);
        }
        let title = ui
            .call(rpc, json!({"query":"Galaxy title","titlesOnly":true}))
            .await?;
        assert_eq!(ids(&title, "threads", "id"), [thread.as_str()]);
        assert!(ids(&title, "matches", "messageId").is_empty());
        let detail = ui
            .call(
                "orchestration.getThreadProjection",
                json!({"threadId":thread}),
            )
            .await?;
        assert_eq!(detail["messages"][3]["streaming"], true);
        assert_eq!(detail["messages"][3]["text"], "Galaxy passage");
        let unchanged = ui.0.database.search_threads(&json!({"query":"passage"}))?;
        assert_eq!(ids(&unchanged, "matches", "messageId"), ["answer"]);
        assert!(!changes.has_changed()?);

        let term = if interrupt {
            ui.call(
                "orchestration.dispatchCommand",
                json!({"type":"run.interrupt",
                "threadId":thread,"runId":"run","commandId":id()}),
            )
            .await?;
            "passage"
        } else {
            write("Galaxy passage", false)?;
            assert_eq!(
                ids(&page("passage").await?, "matches", "messageId"),
                ["answer"]
            );
            write("Galaxy revision", false)?;
            assert!(ids(&page("passage").await?, "matches", "messageId").is_empty());
            ui.0.database.transaction(|db, _| {
                let mut p = Projection::load(db, &thread)?;
                p.finish(db, "run", "completed", None)?;
                p.save(db)
            })?;
            "revision"
        };
        assert_eq!(ids(&page(term).await?, "matches", "messageId"), ["answer"]);
        let former = std::sync::Arc::downgrade(&ui.0);
        drop(ui);
        let ui = crate::test_support::reopen_workspace(former, open).await?;
        let restored = ui.call(rpc, json!({"query":term})).await?;
        assert_eq!(ids(&restored, "matches", "messageId"), ["answer"]);
        let detail = ui
            .call(
                "orchestration.getThreadProjection",
                json!({"threadId":thread}),
            )
            .await?;
        assert_eq!(detail["messages"][3]["streaming"], false);
        assert_eq!(
            detail["runs"][0]["status"],
            if interrupt {
                "interrupted"
            } else {
                "completed"
            }
        );
    }
    Ok(())
}
