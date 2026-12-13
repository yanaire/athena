//! Compare the full read and the mobile client’s 25-row page boundary.
use super::*;
use crate::{Options, Workspace, auth, server};

fn at(minute: u8) -> String {
    format!("2026-09-27T00:{minute:02}:00.000Z")
}

fn ids(page: &Value) -> Vec<&str> {
    page["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect()
}

async fn read(
    ui: &Workspace,
    scope: Value,
    minute: u8,
    after: Option<&str>,
    limit: u8,
) -> Result<Value> {
    let mut input = json!({"before":{"settledAt":at(minute)}, "limit":limit,
        "compactShell":true,"compactIds":true});
    if !scope.is_null() {
        input["projectIds"] = scope;
    }
    if let Some(id) = after {
        input["before"]["threadId"] = json!(id);
    }
    ui.call("orchestration.getOlderSettledThreads", input).await
}

#[tokio::test]
async fn older_settled_counts_and_pages_agree_across_ties_and_reopen() -> Result<()> {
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
    let mut ui = open()?;
    let project = required(&ui.initial(), "bootstrapProjectId")?.to_owned();
    let recent: Vec<_> = (0..24).map(|i| format!("r{i:02}")).collect();
    ui.0.database.transaction(|db, _| {
        insert_project(db, "second", &other, None)?;
        let add = |name: &str, owner: &str, minute, extra: Value| -> Result<()> {
            let mut p = Projection::new(
                name,
                owner,
                &json!({
                    "title": name, "runtimeMode":"approval-required", "interactionMode":"default",
                    "modelSelection":{"instanceId":"codex","model":"offline"}
                }),
            )?;
            let t = &mut p.0["thread"];
            t["settledAt"] = json!(at(minute));
            t["settledOverride"] = json!("settled");
            t.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            p.insert(db)
        };
        for name in &recent {
            add(name, &project, 24, json!({}))?;
        }
        // All four excluded kinds are newer than the 25 visible rows.
        let fork =
            json!({"rootThreadId":"r00","parentThreadId":"r00","relationshipToParent":"fork"});
        let mut child = fork.clone();
        child["relationshipToParent"] = json!("subagent");
        let mut side = fork.clone();
        side["sideChat"] = json!(true);
        for (name, minute, extra) in [
            ("agent", 29, json!({"lineage":child})),
            ("side", 28, json!({"lineage":side})),
            (
                "remote",
                27,
                json!({"delegatedFrom":{"environmentId":"other","threadId":"r00","title":"other"}}),
            ),
            ("active", 26, json!({"settledOverride":"active"})),
            ("deleted", 21, json!({"deletedAt":at(22)})),
            ("b", 20, json!({})),
            ("c", 20, json!({})),
            ("snooze", 10, json!({"snoozedUntil":at(50)})),
            ("fork", 8, json!({"lineage":fork})),
        ] {
            add(name, &project, minute, extra)?;
        }
        add("d", "second", 12, json!({}))
    })?;
    let command = |kind: &str| json!({"type":kind,"threadId":"c","commandId":id()});
    for pass in 0..3 {
        if pass > 0 {
            let kind = if pass == 1 {
                "thread.archive"
            } else {
                "thread.unarchive"
            };
            ui.call("orchestration.dispatchCommand", command(kind))
                .await?;
            let former = std::sync::Arc::downgrade(&ui.0);
            drop(ui);
            ui = crate::test_support::reopen_workspace(former, open).await?;
        }
        let archived = pass == 1;
        let changes = ui.revisions();
        let shell = ui.0.database.shell(false)?;
        // b and c have the same settledAt. A page ends on b; a strict cut excludes both.
        let first = read(&ui, Value::Null, 30, None, 25).await?;
        let next = read(&ui, Value::Null, 20, Some("b"), 25).await?;
        let count = read(&ui, Value::Null, 30, None, 0).await?;
        let all = read(&ui, Value::Null, 30, None, 50).await?;
        let mut expected: Vec<_> = recent.iter().map(String::as_str).collect();
        expected.push("b");
        assert_eq!(ids(&first), expected);
        let tail = ["d", "snooze", "fork"];
        if archived {
            assert_eq!(ids(&next), tail);
        } else {
            assert_eq!(ids(&next), ["c", "d", "snooze", "fork"]);
        }
        assert_eq!(ids(&read(&ui, Value::Null, 20, None, 25).await?), tail);
        assert_eq!(
            ids(&read(&ui, json!(["second"]), 30, None, 25).await?),
            ["d"]
        );
        assert!(ids(&read(&ui, json!([]), 30, None, 25).await?).is_empty());
        assert_eq!(count["threads"], json!([]));
        let counts = count["counts"].as_array().unwrap();
        assert_eq!(counts.len(), 2);
        assert!(counts.contains(&json!({"projectId":"second","count":1})));
        assert!(counts.contains(&json!({"projectId":project,"count":if archived {27} else {28}})));
        for (cursor, total) in [(None, 2), (Some("b"), if archived { 2 } else { 3 })] {
            let scoped = read(&ui, json!([project]), 20, cursor, 0).await?;
            assert_eq!(
                scoped["counts"],
                json!([{"projectId":project,"count":total}])
            );
        }
        let combined = [ids(&first), ids(&next)].concat();
        assert_eq!(ids(&all), combined);
        for page in [&first, &next] {
            assert_eq!(page["counts"], json!([]));
            assert_eq!(page["snapshotSequence"], shell["snapshotSequence"]);
            for row in page["threads"].as_array().unwrap() {
                assert!(shell["threads"].as_array().unwrap().contains(row));
            }
        }
        assert_eq!(count["snapshotSequence"], shell["snapshotSequence"]);
        assert!(!changes.has_changed()?);
        assert_eq!(ui.0.database.shell(false)?, shell);
    }
    Ok(())
}
