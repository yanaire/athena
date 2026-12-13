use super::*;
use crate::{Options, Workspace};

#[tokio::test]
async fn list_subject_includes_only_matching_issue_and_pr_touches_after_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    std::fs::create_dir(&root)?;
    let open = || {
        crate::server::open_control(
            Options::new(root.clone(), dir.path().join("profile")),
            String::new(),
            &crate::auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    // Persist existing journal rows only. No definitions, callbacks or forge requests.
    let issue = forge::reference(
        &json!({"projectId":"p","tracker":"github","host":"a.invalid","scope":"Org/App","key":"7"}),
        &json!({"url":"https://a.invalid/org/app/issues/7"}),
    )?;
    let pr = forge::reference(
        &json!({"projectId":"p","host":"a.invalid","repository":"org/app","number":8}),
        &json!({"url":"https://a.invalid/org/app/pull/8"}),
    )?;
    assert_eq!(
        issue["key"],
        json!(["github", "a.invalid", "org/app", "7"]).to_string()
    );
    assert_eq!(pr["key"], json!(["a.invalid", "org/app", 8]).to_string());
    let finished = |id: &str, at: &str| -> Result<Value> {
        let mut doc = journal::create(&json!({"name":"check","version":1}), &json!({}), None, id)?;
        doc["run"]["startedAt"] = json!(at);
        journal::finish(&mut doc, "completed", Value::Null, Value::Null);
        Ok(doc)
    };
    let mut direct = finished("direct", "2026-01-02T03:04:00Z")?;
    direct["run"]["subject"] = journal::subject(&issue["url"])?;
    let mut touched = finished("touched", "2026-01-02T03:03:00Z")?;
    touched["run"]["tags"] = json!(["review"]);
    touched["run"]["subject"] = journal::subject(&json!({"threadId":"local"}))?;
    journal::reference(&mut touched, issue.clone(), "open");
    journal::reference(&mut touched, issue.clone(), "read");
    journal::reference(&mut touched, pr.clone(), "inspect");
    let mut other = finished("other", "2026-01-02T03:02:00Z")?;
    let mut address = issue["address"].clone();
    address["projectId"] = json!("other");
    address["host"] = json!("b.invalid");
    journal::reference(&mut other, forge::reference(&address, &json!({}))?, "read");
    // A general URL or thread in the reference list is not an issue/PR touch.
    journal::reference(&mut other, journal::subject(&issue["url"])?, "link");
    journal::reference(
        &mut other,
        journal::subject(&json!({"threadId":"local"}))?,
        "note",
    );

    let initial = open()?;
    assert!(!initial.0.workflows_enabled()?);
    initial.0.database.edit_records(|db| {
        for row in [&direct, &touched, &other] {
            save(db, row)?;
        }
        Ok(())
    })?;
    let former = std::sync::Arc::downgrade(&initial.0);
    drop(initial);
    let ui = crate::test_support::reopen_workspace(former, open).await?;
    let all = ui.call("workflows.list", json!({})).await?;
    assert_eq!(
        all["runs"],
        json!([direct["run"], touched["run"], other["run"]])
    );
    let one = json!([touched["run"]]);
    for (filter, expected) in [
        (
            json!({"subject":issue["url"]}),
            json!([direct["run"], touched["run"]]),
        ),
        (json!({"subject":issue["key"]}), one.clone()),
        (json!({"subject":pr["key"]}), one.clone()),
        (json!({"subject":pr["url"]}), one.clone()),
        (json!({"subject":"local"}), one.clone()),
        (
            json!({"subject":issue["url"],"tag":"review","status":"completed","workflow":"check"}),
            one,
        ),
        (
            json!({"subject":"https://a.invalid/org/app/issues/"}),
            json!([]),
        ),
        (
            json!({"subject":"https://A.invalid/org/app/pull/8"}),
            json!([]),
        ),
        (json!({"subject":"7"}), json!([])),
        (json!({"subject":issue["key"],"status":"paused"}), json!([])),
        (json!({"subject":issue["key"],"tag":"other"}), json!([])),
        (json!({"subject":pr["key"],"workflow":"other"}), json!([])),
    ] {
        let page = ui.call("workflows.list", filter.clone()).await?;
        assert_eq!(page["runs"], expected, "{filter}");
        assert!(
            list(&page, "runs")
                .iter()
                .all(|r| list(&all, "runs").contains(r))
        );
    }
    for doc in [&direct, &touched, &other] {
        let id = required(&doc["run"], "runId")?;
        assert_eq!(&ui.0.database.read(|db| run(db, id))?, doc);
    }
    Ok(())
}
