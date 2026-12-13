use super::*;

#[tokio::test]
async fn cleanup_receipts_are_read_only_and_share_the_existing_checkpoint() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let host = crate::server::open_control(
        crate::Options::new(project, dir.path().join("state")),
        String::new(),
        &crate::auth::secret(),
        0,
        Default::default(),
    )?;
    // No catalog, definitions or callbacks. Compare the pre-commit and committed documents.
    assert!(!host.workflows_enabled()?);
    let at = "2026-01-02T03:04:05Z";
    let input = json!({"runId":"r"});
    let mut before = json!({
        "run":{"runId":"r","workflow":"test","version":1,"status":"cancelled","endedAt":at},
        "steps":[{"kind":"queue","status":"completed","name":"@pool:test"}],
        "states":{},"returns":{},"questions":[],"references":[]
    });
    progress(&mut before);
    before["run"]["updatedAt"] = json!(at);
    let db = &host.database;
    db.edit_records(|tx| save(tx, &before))?;
    let mut cleaned = before.clone();
    cleaned["cleaned"] = json!(true);
    let mut success = cleaned.clone();
    success["endReceipt"] = json!({"startedAt":at,"endedAt":at});
    for candidate in [&cleaned, &success] {
        let rollback: Result<()> = db.transaction(|tx, _| {
            let writes = tx.total_changes();
            save(tx, candidate)?;
            assert_eq!(tx.total_changes() - writes, 1);
            assert!(pending(tx)?.is_empty());
            bail!("rollback checkpoint")
        });
        assert_eq!(rollback.unwrap_err().to_string(), "rollback checkpoint");
        assert_eq!(db.read(|db| run(db, "r"))?, before);
        assert_eq!(db.read(pending)?, vec![before.clone()]);
    }

    let detail = || host.workflow_api("workflows.get", &input);
    let subscribed = || host.workflow_api("workflows.subscribe", &json!({}));
    let counts = host.workflow_api("workflows.counts", &json!({}))?;
    for (field, value) in [
        ("cleaned", json!(false)),
        ("cleanupError", json!("failed")),
        ("endReceipt", Value::Null),
        ("endReceipt", json!({"startedAt":at,"endedAt":"bad"})),
        (
            "endReceipt",
            json!({"startedAt":at,"endedAt":"2026-01-01T00:00:00Z"}),
        ),
        (
            "steps",
            json!([{"name":"onEnd","kind":"step","result":"user step"}]),
        ),
    ] {
        let mut invalid = success.clone();
        invalid[field] = value;
        db.edit_records(|tx| save(tx, &invalid))?;
        assert_eq!(detail()?["steps"], invalid["steps"]);
        assert_eq!(subscribed()?["runs"][0], invalid["run"]);
    }
    db.edit_records(|tx| save(tx, &cleaned))?;
    assert_eq!(detail()?["steps"], cleaned["steps"]);
    db.transaction(|tx, _| save(tx, &success))?;
    let shown = detail()?;
    assert_eq!(shown["steps"][1]["name"], "onEnd");
    assert_eq!(shown["steps"].as_array().unwrap().len(), 2);
    assert_eq!(detail()?, shown);
    assert_eq!(
        subscribed()?["runs"][0]["progress"],
        json!({
            "done":1, "failed":0,"step":{"kind":"step","status":"completed","name":"onEnd","startedAt":at}
        })
    );
    assert_eq!(host.workflow_api("workflows.counts", &json!({}))?, counts);
    assert_eq!(
        host.workflow_api("workflows.list", &json!({}))?["runs"][0],
        success["run"]
    );
    assert_eq!(db.read(|db| run(db, "r"))?, success);
    assert_eq!(db.read(run_rows)?, vec![success["run"].clone()]);
    assert!(db.read(pending)?.is_empty());
    assert!(!db.read(|db| ready(db, &success, &[]))?);

    // Reject the existing run write itself. Prior and new document shapes
    // both keep exactly the pre-existing pending entry, never a second one.
    let mut blocked = before.clone();
    blocked["run"]["runId"] = json!("blocked");
    db.edit_records(|tx| {
        save(tx, &blocked)?;
        tx.execute_batch(
            "CREATE TEMP TRIGGER reject_test_checkpoint BEFORE UPDATE ON records
             WHEN NEW.namespace='workflow-runs' AND NEW.key='blocked'
             BEGIN SELECT RAISE(ABORT, 'rejected checkpoint'); END;",
        )?;
        Ok(())
    })?;
    for mut candidate in [cleaned, success] {
        candidate["run"]["runId"] = json!("blocked");
        let err = db.transaction(|tx, _| save(tx, &candidate)).unwrap_err();
        assert!(err.to_string().contains("rejected checkpoint"), "{err}");
        assert_eq!(db.read(pending)?, vec![blocked.clone()]);
        assert_eq!(db.read(|db| run(db, "blocked"))?, blocked);
    }
    Ok(())
}
