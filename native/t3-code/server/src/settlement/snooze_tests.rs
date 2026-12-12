//! A fresh command to wake an already awake thread is not new activity.
use super::*;
use crate::{Options, Workspace, auth, server};

fn unsnooze(thread: &str) -> Value {
    json!({"type":"thread.unsnooze","threadId":thread,"commandId":id(),"reason":"user"})
}

#[tokio::test]
async fn repeated_unsnooze_preserves_recency_and_startup_selection() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let open = || {
        server::open_control(
            Options::new(project.clone(), root.path().join("profile")),
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    let ui = open()?;
    let active = ui.initial()["bootstrapThreadId"].clone();
    // A stale sidebar command from another window targets an older, already awake row.
    let old = id();
    let mut p = Projection::new(
        &old,
        required(&ui.initial(), "bootstrapProjectId")?,
        &json!({
            "title":"Fixture","modelSelection":{"instanceId":"codex","model":"fixture"},
            "runtimeMode":"approval-required","interactionMode":"default"
        }),
    )?;
    let stamp = json!("2020-04-12T10:30:00.000Z");
    p.0["thread"]["createdAt"] = stamp.clone();
    p.0["thread"]["lastSnoozeWakeAt"] = stamp.clone();
    p.0["thread"]["updatedAt"] = stamp.clone();
    p.0["updatedAt"] = stamp;
    ui.0.database.transaction(|db, _| p.insert(db))?;
    let shell = "orchestration.subscribeShell";
    let dispatch = "orchestration.dispatchCommand";
    let detail = "orchestration.getThreadProjection";
    let query = json!({"threadId":old});
    let before = ui.call(shell, json!({})).await?["snapshot"].take();
    assert_eq!(before["threads"][0]["id"], active);
    let cmd = unsnooze(&old);
    let ack = ui.call(dispatch, cmd.clone()).await?;
    let after = ui.call(shell, json!({})).await?["snapshot"].take();
    assert_eq!(after["snapshotSequence"], ack["sequence"]);
    assert_ne!(before["snapshotSequence"], after["snapshotSequence"]);
    assert_eq!(after["threads"][0]["id"], active);
    assert_eq!(before["threads"], after["threads"]);
    assert_eq!(ui.call(detail, query.clone()).await?, p.0);
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, open).await?;
    assert_eq!(ui.initial()["bootstrapThreadId"], active);

    let until = iso(Utc::now() + chrono::TimeDelta::hours(1));
    ui.call(
        dispatch,
        json!({"type":"thread.snooze","commandId":id(),"threadId":old,
        "snoozedUntil":until}),
    )
    .await?;
    // Replaying a command is distinct from sending a new one.
    assert_eq!(ui.call(dispatch, cmd).await?, ack);
    assert_eq!(
        ui.call(detail, query.clone()).await?["thread"]["snoozedUntil"],
        until
    );
    ui.call(dispatch, unsnooze(&old)).await?;
    let woke = ui.call(detail, query.clone()).await?;
    assert!(woke["thread"]["snoozedUntil"].is_null());
    assert!(woke["thread"]["snoozedAt"].is_null());
    assert_ne!(
        woke["thread"]["lastSnoozeWakeAt"],
        p.0["thread"]["lastSnoozeWakeAt"]
    );
    assert_eq!(
        woke["thread"]["lastSnoozeWakeAt"],
        woke["thread"]["updatedAt"]
    );
    assert_eq!(woke["updatedAt"], woke["thread"]["updatedAt"]);
    ui.call(dispatch, unsnooze(&old)).await?;
    assert_eq!(ui.call(detail, query).await?, woke);
    Ok(())
}

#[test]
fn expired_but_stored_snooze_counts_as_one_manual_wake() -> Result<()> {
    let at = json!("2020-04-12T12:00:00.000Z");
    let mut thread = json!({
        "snoozedAt":"2020-04-12T10:00:00.000Z",
        "snoozedUntil":"2020-04-12T11:00:00.000Z",
        "updatedAt":"2020-04-12T10:00:00.000Z"
    });
    let cmd = unsnooze("fixture");
    organize(&mut thread, "thread.unsnooze", &cmd, at.clone())?;
    assert_eq!(thread["updatedAt"], at);
    assert_eq!(thread["lastSnoozeWakeAt"], at);
    let woke = thread.clone();
    organize(
        &mut thread,
        "thread.unsnooze",
        &unsnooze("fixture"),
        json!("2020-04-12T13:00:00.000Z"),
    )?;
    assert_eq!(thread, woke);
    Ok(())
}
