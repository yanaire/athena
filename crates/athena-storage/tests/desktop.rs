use athena_storage::{DesktopStore, Store};
use serde_json::json;

#[test]
fn project_switches_restore_only_their_scoped_session_and_model() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let cli = Store::open(&path).unwrap();
    cli.begin_run("cli-session", "cli-run", "private CLI prompt")
        .unwrap();
    cli.finish("cli-session", "cli-run", "run.cancelled", &json!({}))
        .unwrap();
    drop(cli);

    let store = DesktopStore::open(&path, None).unwrap();
    assert!(store.selection().unwrap().projects.is_empty());
    store.create_project("one", " First ").unwrap();
    store.create_session("one", "first", "Notes").unwrap();
    store.select_model("one", "local:1", true).unwrap();
    store.create_project("two", "Second").unwrap();
    store
        .create_session("two", "second", "Other notes")
        .unwrap();
    assert_eq!(
        store.select_session("two", "first").unwrap_err().code,
        "session_not_found"
    );
    assert_eq!(
        store
            .require_session("two", "cli-session")
            .unwrap_err()
            .code,
        "session_not_found"
    );
    assert_eq!(
        store.session_model("two", "second").unwrap_err().code,
        "no_model"
    );
    assert_eq!(
        store.selection().unwrap().selected_session_id.as_deref(),
        Some("second")
    );
    assert_eq!(
        store
            .select_project("one")
            .unwrap()
            .selected_session_id
            .as_deref(),
        Some("first")
    );
    drop(store);

    let store = DesktopStore::open(&path, None).unwrap();
    let snapshot = store.selection().unwrap();
    assert_eq!(snapshot.selected_project_id.as_deref(), Some("one"));
    assert_eq!(snapshot.selected_session_id.as_deref(), Some("first"));
    assert_eq!(snapshot.sessions.len(), 1);
    assert_eq!(snapshot.sessions[0].id, "first");
    assert_eq!(snapshot.projects[0].name, "First");
    assert_eq!(
        store.session_model("one", "first").unwrap(),
        ("local:1".into(), true)
    );
}

#[test]
fn scoped_recovery_preserves_a_live_writer_and_finishes_a_dead_one_once() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let writer = DesktopStore::open(&path, None).unwrap();
    let reader = DesktopStore::open(&path, None).unwrap();
    writer.create_project("project", "Project").unwrap();
    writer
        .create_session("project", "session", "Session")
        .unwrap();
    writer
        .journal()
        .begin_run("session", "run", "Prompt")
        .unwrap();

    assert_eq!(
        reader.recover_session("other", "session").unwrap_err().code,
        "session_not_found"
    );
    reader.recover_session("project", "session").unwrap();
    assert_eq!(reader.journal().last_seq("session").unwrap(), 1);
    drop(writer);
    reader.recover_session("project", "session").unwrap();
    reader.recover_session("project", "session").unwrap();

    let events = reader.journal().replay("session", 0).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, "run.interrupted");
    assert!(reader.journal().history("session").unwrap().is_empty());
}
