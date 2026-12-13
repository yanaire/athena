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
