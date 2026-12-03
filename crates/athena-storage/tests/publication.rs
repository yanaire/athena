use athena_storage::DesktopStore;
#[test]
fn publications_bind_bytes_project_and_versions_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let store = DesktopStore::open(&db, None).unwrap();
    for p in ["p", "q"] {
        store.create_project(p, p).unwrap();
    }
    let first = store
        .publish("p", "notes.csv", "text/csv", None, b"x\n3\n")
        .unwrap();
    let next = store
        .publish("p", "notes.csv", "text/csv", None, b"x\n4\n")
        .unwrap();
    assert_eq!(first.version, 1);
    assert_eq!(next.version, 2);
    assert_ne!(first.sha256, next.sha256);
    assert!(store.publication("q", "notes.csv", 1).is_err());
    assert!(store
        .publish("p", "../notes.csv", "text/csv", None, b"x")
        .is_err());
    assert!(store
        .publish(
            "p",
            "notes.csv",
            "text/csv",
            Some(("foreign", "fake")),
            b"x"
        )
        .is_err());
    drop(store);
    let reopened = DesktopStore::open(&db, None).unwrap();
    assert_eq!(
        reopened.publication("p", "notes.csv", 1).unwrap(),
        (first, b"x\n3\n".to_vec())
    );
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE native_publications SET bytes=x'00' WHERE version=1",
            [],
        )
        .unwrap();
    assert_eq!(
        reopened.publication("p", "notes.csv", 1).unwrap_err().code,
        "integrity_error"
    );
}

#[test]
fn publication_pages_stay_project_scoped_and_do_not_load_oversized_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let store = DesktopStore::open(&db, None).unwrap();
    for project in ["p", "q"] {
        store.create_project(project, project).unwrap();
    }
    store
        .publish("q", "foreign.txt", "text/plain", None, b"foreign")
        .unwrap();
    for n in 1..=34 {
        let receipt = store
            .publish("p", "notes.txt", "text/plain", None, &[n])
            .unwrap();
        assert_eq!(receipt.version, u64::from(n));
    }
    let first = store.publications_page("p", None).unwrap();
    assert_eq!(first.editions.len(), 32);
    assert!(first
        .editions
        .iter()
        .all(|receipt| receipt.project == "p" && receipt.name == "notes.txt"));
    assert_eq!(first.next_after.as_ref().unwrap().version, 32);
    let last = store
        .publications_page("p", first.next_after.as_ref())
        .unwrap();
    assert_eq!(
        last.editions
            .iter()
            .map(|receipt| receipt.version)
            .collect::<Vec<_>>(),
        [33, 34]
    );
    assert!(last.next_after.is_none());
    let foreign = store.publications_page("q", None).unwrap();
    assert_eq!(foreign.editions.len(), 1);
    assert_eq!(foreign.editions[0].name, "foreign.txt");

    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE native_publications SET bytes=zeroblob(?1) WHERE project='p' AND version=34",
            [athena_storage::publication::MAX_PUBLICATION_BYTES as i64 + 1],
        )
        .unwrap();
    assert_eq!(
        store.publication("p", "notes.txt", 34).unwrap_err().code,
        "integrity_error"
    );
}

#[test]
fn failed_bundle_insertion_rolls_back_earlier_artifacts() {
    use athena_storage::publication::Publication;

    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("private/bundle.sqlite");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("project", "Project").unwrap();
    assert!(store
        .publications_page("project", None)
        .unwrap()
        .editions
        .is_empty());
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_figure BEFORE INSERT ON native_publications
            WHEN NEW.name='figure.png' BEGIN SELECT RAISE(ABORT, 'fixture insert failure'); END;",
        )
        .unwrap();
    let editions = [
        Publication {
            name: "curve.csv",
            media_type: "text/csv",
            bytes: b"f,gain\n100,0.7",
        },
        Publication {
            name: "figure.png",
            media_type: "image/png",
            bytes: b"triggered failure",
        },
    ];
    assert_eq!(
        store
            .publish_bundle("project", None, &editions)
            .unwrap_err()
            .code,
        "storage_error"
    );
    assert!(store
        .publications_page("project", None)
        .unwrap()
        .editions
        .is_empty());
}

#[test]
fn cancellation_preserves_published_editions_and_retry_version_numbers() {
    use athena_core::EngineError;
    use athena_storage::publication::Publication;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let store = DesktopStore::open(&db, None).unwrap();
    store.create_project("p", "Project").unwrap();
    store.create_session("p", "s", "Session").unwrap();
    let original = store
        .publish("p", "paper.md", "text/markdown", None, b"Original")
        .unwrap();
    let bundle = [
        Publication {
            name: "paper.md",
            media_type: "text/markdown",
            bytes: b"Revision",
        },
        Publication {
            name: "data.csv",
            media_type: "text/csv",
            bytes: b"x\n1\n",
        },
    ];
    store
        .journal()
        .begin_run("s", "cancelled", "Draft")
        .unwrap();
    store
        .journal()
        .finish("s", "cancelled", "run.cancelled", &json!({}))
        .unwrap();
    assert_eq!(
        store
            .publish_bundle("p", Some(("s", "cancelled")), &bundle)
            .unwrap_err()
            .code,
        "invalid_producer"
    );

    store.journal().begin_run("s", "done", "Revise").unwrap();
    store
        .journal()
        .complete("s", "done", &[], &json!({}))
        .unwrap();
    let producer = Some(("s", "done"));
    let error = store
        .publish_bundle_checked("p", producer, &bundle, || {
            Err(EngineError::new(
                "cancelled",
                "Export cancelled before commit.",
            ))
        })
        .unwrap_err();
    assert_eq!(error.code, "cancelled");
    drop(store);

    let reopened = DesktopStore::open_existing(&db).unwrap();
    assert_eq!(
        reopened.publications_page("p", None).unwrap().editions,
        std::slice::from_ref(&original)
    );
    assert_eq!(
        reopened.publication("p", "paper.md", 1).unwrap(),
        (original, b"Original".to_vec())
    );
    let receipts = reopened.publish_bundle("p", producer, &bundle).unwrap();
    assert_eq!((receipts[0].version, receipts[1].version), (2, 1));
    for (receipt, edition) in receipts.into_iter().zip(bundle) {
        assert_eq!(receipt.run.as_deref(), Some("done"));
        assert_eq!(
            reopened
                .publication("p", edition.name, receipt.version)
                .unwrap(),
            (receipt, edition.bytes.to_vec())
        );
    }
}
