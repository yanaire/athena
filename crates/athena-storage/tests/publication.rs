use athena_storage::DesktopStore;
#[test]
fn publications_bind_bytes_project_and_versions_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("native.db");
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
