//! Sidebar tags change the revision, not the thread's activity timestamp.
use super::*;
use crate::{Options, Workspace, auth, server};

fn open(root: &std::path::Path) -> Result<Workspace> {
    let project = root.join("project");
    std::fs::create_dir_all(&project)?;
    Ok(Workspace(server::open_control(
        Options::new(project, root.join("profile")),
        String::new(),
        &auth::secret(),
        0,
        Default::default(),
    )?))
}

fn tag(thread: &str, text: &str, tagged: bool) -> Value {
    json!({"type":"thread.tag.set","threadId":thread,"commandId":id(),"tag":text,"tagged":tagged})
}

async fn shell(ui: &Workspace) -> Result<Value> {
    Ok(ui.call("orchestration.subscribeShell", json!({})).await?["snapshot"].take())
}

#[tokio::test]
async fn tag_changes_publish_without_changing_recency_or_startup_selection() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let active = ui.initial()["bootstrapThreadId"].clone();
    // Seed a historical conversation so timestamps cannot tie on a coarse clock.
    let older = id();
    let stamp = "2020-04-12T10:30:00.000Z";
    let mut p = Projection::new(
        &older,
        required(&ui.initial(), "bootstrapProjectId")?,
        &json!({
            "title":"Research","modelSelection":{"instanceId":"codex","model":"fixture"},
            "runtimeMode":"approval-required","interactionMode":"default"
        }),
    )?;
    p.0["thread"]["createdAt"] = json!(stamp);
    p.0["thread"]["updatedAt"] = json!(stamp);
    p.0["updatedAt"] = json!(stamp);
    ui.0.database.transaction(|db, _| p.insert(db))?;
    let original = shell(&ui).await?;
    assert_eq!(original["threads"][0]["id"], active);
    assert_eq!(original["threads"][1]["id"], older);
    let mut changes = ui.revisions();
    for (text, tagged, expected) in [
        ("  demo ", true, json!(["demo"])),
        ("demo", true, json!(["demo"])),
        ("Demo", true, json!(["demo", "Demo"])),
        ("demo", false, json!(["Demo"])),
        ("Demo", false, json!([])),
        ("연구", true, json!(["연구"])),
    ] {
        let input = tag(&older, text, tagged);
        let ack = ui
            .call("orchestration.dispatchCommand", input.clone())
            .await?;
        assert!(changes.has_changed()?);
        assert_eq!(ack["sequence"], *changes.borrow_and_update());
        assert_eq!(ui.call("orchestration.dispatchCommand", input).await?, ack);
        assert!(!changes.has_changed()?);
        let s = shell(&ui).await?;
        assert_eq!(s["snapshotSequence"], ack["sequence"]);
        assert_eq!(s["threads"][0], original["threads"][0]);
        let row = &s["threads"][1];
        assert_eq!(row["id"], older);
        assert_eq!(row["updatedAt"], stamp);
        if expected == json!([]) {
            assert!(row.get("tags").is_none());
        } else {
            assert_eq!(row["tags"], expected);
        }
        let detail = ui
            .call(
                "orchestration.getThreadProjection",
                json!({"threadId":older}),
            )
            .await?;
        assert_eq!(detail["thread"]["tags"], expected);
        assert_eq!(detail["thread"]["updatedAt"], stamp);
        assert_eq!(detail["updatedAt"], stamp);
    }
    let former = std::sync::Arc::downgrade(&ui.0);
    drop(changes);
    drop(ui);
    let ui = crate::test_support::reopen_workspace(former, || open(root.path())).await?;
    assert_eq!(ui.initial()["bootstrapThreadId"], active);
    assert_eq!(shell(&ui).await?["threads"][1]["tags"], json!(["연구"]));
    ui.call(
        "orchestration.dispatchCommand",
        json!({"commandId":id(),"threadId":older,
        "type":"thread.metadata.update","title":"Revised"}),
    )
    .await?;
    let summary = shell(&ui).await?;
    let row = summary["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == older)
        .unwrap();
    assert_ne!(row["updatedAt"], stamp);
    assert_eq!(row["tags"], json!(["연구"]));
    Ok(())
}

#[tokio::test]
async fn tag_input_matches_trimmed_utf16_contract_and_rolls_back_invalid_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ui = open(root.path())?;
    let thread = required(&ui.initial(), "bootstrapThreadId")?.to_owned();
    let max = "🔬".repeat(32);
    let padded = format!("\u{feff} {max}\u{a0}");
    ui.call("orchestration.dispatchCommand", tag(&thread, &padded, true))
        .await?;
    let snapshot = shell(&ui).await?;
    assert_eq!(snapshot["threads"][0]["tags"], json!([max]));
    for invalid in [
        format!("{max}a"),
        "a\nb".into(),
        "\u{feff}".into(),
        "\u{85}abc".into(),
    ] {
        assert!(
            ui.call(
                "orchestration.dispatchCommand",
                tag(&thread, &invalid, true)
            )
            .await
            .is_err()
        );
    }
    assert_eq!(shell(&ui).await?, snapshot);
    Ok(())
}
