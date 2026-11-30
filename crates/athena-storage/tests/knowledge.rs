use athena_storage::{knowledge::KnowledgeChange as Change, DesktopStore};

#[test]
fn operator_notebooks_scope_sources_memory_and_pins_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/knowledge.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("p", "Lab").unwrap();
    store
        .create_session("p", "session", "Measurements")
        .unwrap();
    store.ensure_default_team("p").unwrap();
    let edition = store
        .publish("p", "data.csv", "text/csv", None, b"value\n3")
        .unwrap();
    let add = |source| Change::Add {
        request_id: "e0fb57f1-7210-402e-a3e6-fae549e7d9d7".into(),
        title: "Reading".into(),
        body: "First sample".into(),
        source: Some(source),
    };
    assert!(store
        .change_knowledge(
            "p",
            "session",
            None,
            add(athena_storage::publication::Receipt {
                sha256: "0".repeat(64),
                ..edition.clone()
            })
        )
        .is_err());
    let notebook = store
        .change_knowledge("p", "session", None, add(edition.clone()))
        .unwrap();
    let note = &notebook.notes[0];
    assert_eq!(note.source.as_ref(), Some(&edition));
    assert_eq!(note.session_id, "session");
    assert_eq!(note.session_name, "Measurements");
    assert_eq!(
        store
            .change_knowledge("p", "session", None, add(edition.clone()))
            .unwrap()
            .notes
            .len(),
        1
    );
    let pin = || Change::Pin {
        id: note.id,
        revision: note.revision,
        pinned: true,
    };
    store.change_knowledge("p", "session", None, pin()).unwrap();
    assert!(store.change_knowledge("p", "session", None, pin()).is_err());
    assert!(store
        .change_knowledge("p", "session", Some("data-analyst"), pin())
        .is_err());
    let memory = |body: &str| Change::Memory {
        expected: String::new(),
        body: body.into(),
    };
    store
        .change_knowledge("p", "session", None, memory("Project units"))
        .unwrap();
    store
        .change_knowledge(
            "p",
            "session",
            Some("data-analyst"),
            memory("Private calibration"),
        )
        .unwrap();
    assert_eq!(
        store.bot_memory("p", "data-analyst").unwrap(),
        "Private calibration"
    );
    assert_eq!(
        store.journal().project_memory("p").unwrap(),
        "Project units"
    );
    assert!(store
        .change_knowledge("p", "session", None, memory("Stale write"))
        .is_err());
    let edit = Change::Edit {
        id: note.id,
        revision: note.revision + 1,
        title: "Corrected reading".into(),
        body: "Units confirmed".into(),
    };
    store.change_knowledge("p", "session", None, edit).unwrap();
    drop(store);
    let store = DesktopStore::open_existing(&path).unwrap();
    let note = &store.knowledge("p", "session", None).unwrap().notes[0];
    assert!(note.pinned);
    assert_eq!(note.source.as_ref(), Some(&edition));
    assert_eq!(note.title, "Corrected reading");
    assert!(store
        .knowledge("p", "session", Some("data-analyst"))
        .unwrap()
        .notes
        .is_empty());
    store.create_project("other", "Other").unwrap();
    store
        .create_session("other", "other-session", "Other session")
        .unwrap();
    assert!(store.knowledge("p", "session", None).is_err());
    assert!(store.change_knowledge("p", "session", None, pin()).is_err());
    assert!(store
        .knowledge("other", "other-session", None)
        .unwrap()
        .notes
        .is_empty());
    assert!(store.journal().project_memory("other").unwrap().is_empty());
}

#[test]
fn archive_notebooks_are_read_only() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&dir.path().join("private/notebook.db"), None).unwrap();
    store.create_project("p", "Lab").unwrap();
    let tree=br#"{"type":"session","version":3,"cwd":"/project","id":"source","timestamp":"2025-02-01T00:00:00Z"}
{"type":"message","message":{"role":"user","content":"sample"},"parentId":null,"id":"u","timestamp":"2025-02-01T01:00:00Z"}
"#;
    let digest = format!("{:x}", Sha256::digest(tree));
    store.import_pi_tree("p", &digest, tree.as_slice()).unwrap();
    let branch = &store
        .import_pi_archive("p", "source", &digest)
        .unwrap()
        .branches[0];
    store.select_session("p", &branch.session_id).unwrap();
    assert!(store.knowledge("p", &branch.session_id, None).is_ok());
    let failure = store
        .change_knowledge(
            "p",
            &branch.session_id,
            None,
            Change::Memory {
                expected: String::new(),
                body: "blocked".into(),
            },
        )
        .err()
        .unwrap();
    assert_eq!(failure.code, "pi_archive_read_only");
    assert!(store.journal().project_memory("p").unwrap().is_empty());
}
