//! Manual ordering is not new activity. Test the shell and startup fallback, not UI sort order.
use super::*;
use crate::{Options, Workspace, auth, server};

#[tokio::test]
async fn active_reorder_preserves_activity_and_startup_selection() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("project");
    std::fs::create_dir(&path)?;
    let open = || {
        server::open_control(
            Options::new(path.clone(), root.path().join("profile")),
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )
        .map(Workspace)
    };
    let ui = open()?;
    let initial = ui.initial();
    let project = required(&initial, "bootstrapProjectId")?;
    let stamp = "2020-04-12T10:30:00.000Z";
    ui.0.database.transaction(|db, _| {
        for name in ["older", "pinned", "settled"] {
            let mut p = Projection::new(
                name,
                project,
                &json!({
                    "title":name, "modelSelection":{"instanceId":"codex","model":"fixture"},
                    "runtimeMode":"approval-required", "interactionMode":"default"
                }),
            )?;
            p.0["thread"]["createdAt"] = json!(stamp);
            p.0["thread"]["updatedAt"] = json!(stamp);
            p.0["updatedAt"] = json!(stamp);
            if name == "pinned" {
                p.0["thread"]["pinnedAt"] = json!(stamp);
            }
            if name == "settled" {
                settle(&mut p.0["thread"], json!(stamp));
            }
            p.insert(db)?;
        }
        Ok(())
    })?;
    let dispatch = "orchestration.dispatchCommand";
    let reorder = |thread: &str, key: &str| {
        json!({"type":"thread.active.reorder",
        "commandId":id(), "threadId":thread,"orderKey":key})
    };
    let before = ui.0.database.shell(false)?;
    assert_eq!(before["threads"][0]["id"], initial["bootstrapThreadId"]);
    for other in ["pinned", "settled"] {
        assert!(ui.call(dispatch, reorder(other, "a0")).await.is_err());
    }
    assert_eq!(ui.0.database.shell(false)?, before);

    let mut changes = ui.revisions();
    for key in ["a0", "a1"] {
        let cmd = reorder("older", key);
        let ack = ui.call(dispatch, cmd.clone()).await?;
        assert!(changes.has_changed()?);
        assert_eq!(ack["sequence"], *changes.borrow_and_update());
        assert_eq!(ui.call(dispatch, cmd).await?, ack);
        assert!(!changes.has_changed()?);
        let shell = ui.call("orchestration.subscribeShell", json!({})).await?["snapshot"].take();
        assert_eq!(shell["snapshotSequence"], ack["sequence"]);
        assert_eq!(shell["threads"][0]["id"], initial["bootstrapThreadId"]);
        let row = shell["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "older")
            .unwrap();
        assert_eq!(row["updatedAt"], stamp);
        assert_eq!(row["activeOrderKey"], key);
        assert!(row["activeOrderAt"].is_string());
        assert_ne!(row["activeOrderAt"], stamp);
        let p = ui
            .call(
                "orchestration.getThreadProjection",
                json!({"threadId":"older"}),
            )
            .await?;
        assert_eq!(p["thread"]["activeOrderKey"], key);
        assert_eq!(p["thread"]["activeOrderAt"], row["activeOrderAt"]);
        assert_eq!(p["thread"]["updatedAt"], stamp);
        assert_eq!(p["updatedAt"], stamp);
    }
    let saved = ui.0.database.detail("older")?["projection"].take();
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(changes);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, open).await?;
    assert_eq!(
        ui.initial()["bootstrapThreadId"],
        initial["bootstrapThreadId"]
    );
    assert_eq!(ui.0.database.detail("older")?["projection"], saved);
    // An explicitly saved window selection still overrides the fallback.
    ui.save_window_state(json!({"thread":"older"}))?;
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, open).await?;
    assert_eq!(ui.initial()["bootstrapThreadId"], "older");
    Ok(())
}
