use athena_core::{Message, Role};
use athena_storage::Store;
use serde_json::json;
#[cfg(unix)]
use std::fs;

#[test]
fn committed_events_and_context_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let store = Store::open(&db).unwrap();
    let event = store.begin_run("s", "r", "hello").unwrap();
    assert_eq!(event.seq, 1);
    let message = Message::text(Role::Assistant, "result");
    let end = store
        .complete(
            "s",
            "r",
            std::slice::from_ref(&message),
            &json!({"ok":true}),
        )
        .unwrap();
    assert_eq!(end.seq, 2);
    drop(store);

    let reopened = Store::open_existing(&db).unwrap();
    assert_eq!(
        reopened.history("s").unwrap(),
        [Message::text(Role::User, "hello"), message]
    );
    assert_eq!(
        reopened.history_bounded("s", 1).unwrap_err().code,
        "context_limit"
    );
    assert_eq!(reopened.replay("s", 1).unwrap(), [end]);
    assert!(reopened.replay("s", u64::MAX).unwrap().is_empty());
    assert!(reopened.replay("other", 0).unwrap().is_empty());
    assert_eq!(
        reopened.begin_run("s", "r", "retry").unwrap_err().code,
        "duplicate_run"
    );
}

#[test]
fn distinct_sessions_run_in_parallel_and_only_owner_can_write() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let a = Store::open(&db).unwrap();
    let b = Store::open(&db).unwrap();
    a.begin_run("one", "r1", "first").unwrap();
    assert_eq!(
        b.begin_run("one", "r2", "duplicate").unwrap_err().code,
        "session_busy"
    );
    assert!(b
        .record_event("one", "r1", "model.delta", &json!("foreign"))
        .is_err());
    assert!(b.finish("one", "r1", "run.failed", &json!({})).is_err());
    assert_eq!(b.begin_run("two", "r2", "parallel").unwrap().seq, 1);
    assert!(a
        .record_event("one", "r1", "run.failed", &json!("fake"))
        .is_err());
    assert!(a
        .record_event("two", "r1", "model.delta", &json!("foreign"))
        .is_err());
    assert_eq!(a.replay("one", 0).unwrap().len(), 1);
    a.finish("one", "r1", "run.cancelled", &json!({})).unwrap();
    assert!(a
        .record_event("one", "r1", "model.delta", &json!("late"))
        .is_err());
    assert!(b.history("one").unwrap().is_empty());
    b.begin_run("one", "r3", "new instruction").unwrap();
    assert_eq!(
        b.history("one").unwrap(),
        [Message::text(Role::User, "new instruction")]
    );
}

#[test]
fn abandoned_lease_is_recovered_once_without_replaying_failed_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let first = Store::open(&db).unwrap();
    let next = Store::open(&db).unwrap();
    first.begin_run("s", "old", "abandoned").unwrap();
    first
        .record_event("s", "old", "model.delta", &json!({"text":"part"}))
        .unwrap();
    drop(first);
    let start = next.begin_run("s", "new", "continue").unwrap();
    assert_eq!(start.seq, 4);
    let events = next.replay("s", 1).unwrap();
    assert_eq!(
        events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        ["model.delta", "run.interrupted", "run.started"]
    );
    assert_eq!(events[1].run_id, "old");
    assert_eq!(
        next.history("s").unwrap(),
        [Message::text(Role::User, "continue")]
    );
}

#[test]
fn competing_reopened_writers_interrupt_once_and_only_one_can_finish() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let original = Store::open(&db).unwrap();
    original.begin_run("s", "old", "abandoned").unwrap();
    drop(original);

    let a = Store::open_existing(&db).unwrap();
    let b = Store::open_existing(&db).unwrap();
    let start = std::sync::Barrier::new(2);
    let claim = |store: &Store, id| {
        start.wait();
        store.begin_run("s", id, "resume")
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| claim(&a, "a"));
        let second = claim(&b, "b");
        (first.join().unwrap(), second)
    });
    let (winner, loser, run, rejected) = if first.is_ok() {
        (&a, &b, "a", second)
    } else {
        assert!(second.is_ok());
        (&b, &a, "b", first)
    };
    assert_eq!(rejected.unwrap_err().code, "session_busy");
    assert_eq!(
        loser
            .finish("s", run, "run.cancelled", &json!({}))
            .unwrap_err()
            .code,
        "inactive_run"
    );
    winner.complete("s", run, &[], &json!({})).unwrap();
    drop((a, b));

    let reopened = Store::open_existing(&db).unwrap();
    let events = reopened.replay("s", 0).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.seq, e.run_id.as_str(), e.kind.as_str()))
            .collect::<Vec<_>>(),
        [
            (1, "old", "run.started"),
            (2, "old", "run.interrupted"),
            (3, run, "run.started"),
            (4, run, "run.completed")
        ]
    );
    assert_eq!(
        reopened.history("s").unwrap(),
        [Message::text(Role::User, "resume")]
    );
}

#[cfg(unix)]
#[test]
fn never_mutates_legacy_or_unknown_schema_and_rejects_linked_paths() {
    use rusqlite::Connection;
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    assert!(Store::open_existing(&db).is_err());
    assert!(!db.parent().unwrap().exists());
    let valid = Store::open(&db).unwrap();
    assert_eq!(
        fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let link = db.with_extension("linked");
    symlink(&db, &link).unwrap();
    assert!(Store::open(&link).is_err());
    let alias = db.with_extension("hard");
    fs::hard_link(&db, &alias).unwrap();
    assert!(Store::open(&alias).is_err());
    fs::remove_file(alias).unwrap();
    drop(valid);
    let sqlite = Connection::open(&db).unwrap();
    sqlite.pragma_update(None, "user_version", 2).unwrap();
    drop(sqlite);
    let before = fs::read(&db).unwrap();
    assert_eq!(Store::open(&db).err().unwrap().code, "incompatible_store");
    assert_eq!(fs::read(&db).unwrap(), before);
    let legacy = db.with_file_name("workspace.sqlite");
    let sqlite = Connection::open(&legacy).unwrap();
    sqlite
        .execute_batch("CREATE TABLE projects(id TEXT); INSERT INTO projects VALUES ('retained');")
        .unwrap();
    drop(sqlite);
    fs::set_permissions(&legacy, fs::Permissions::from_mode(0o600)).unwrap();
    let before = fs::read(&legacy).unwrap();
    assert_eq!(
        Store::open(&legacy).err().unwrap().code,
        "incompatible_store"
    );
    assert_eq!(fs::read(&legacy).unwrap(), before);
    fs::set_permissions(&legacy, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(Store::open(&legacy).err().unwrap().code, "storage_path");
}

#[cfg(unix)]
#[test]
fn rejects_private_database_under_replaceable_ancestor() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let unsafe_parent = temp.path().join("public");
    let private = unsafe_parent.join("private");
    fs::create_dir_all(&private).unwrap();
    fs::set_permissions(&unsafe_parent, fs::Permissions::from_mode(0o777)).unwrap();
    let db = private.join("native.db");
    assert_eq!(Store::open(&db).err().unwrap().code, "storage_path");
    assert!(!db.exists());
}

#[test]
fn page_cursors_are_exclusive_per_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("private/native.db")).unwrap();
    store.begin_run("local", "run", "test").unwrap();
    store
        .record_event("local", "run", "model.text_delta", &json!({"text":"hello"}))
        .unwrap();
    store
        .complete(
            "local",
            "run",
            &[Message::text(Role::Assistant, "hello")],
            &json!({}),
        )
        .unwrap();
    assert_eq!(store.last_seq("local").unwrap(), 3);
    assert_eq!(store.last_seq("other").unwrap(), 0);
    let first = store.replay_page("local", 0, 2).unwrap();
    assert_eq!(first.len(), 2);
    let second = store
        .replay_page("local", first.last().unwrap().seq, 2)
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].kind, "run.completed");
    assert!(store.replay_page("local", 0, 257).is_err());
    assert!(store.replay_page("local", 0, 0).is_err());
}

#[test]
fn failed_terminal_transaction_keeps_checkpoint_atomic_and_writer_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("private/native.db");
    let store = Store::open(&db).unwrap();
    store.begin_run("s", "old", "prompt").unwrap();
    let connection = rusqlite::Connection::open(&db).unwrap();
    connection.execute_batch(
        "CREATE TRIGGER reject_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'disk fault'); END;"
    ).unwrap();
    let assistant = Message::text(Role::Assistant, "never committed");
    assert!(store
        .complete("s", "old", &[assistant], &json!({}))
        .is_err());
    assert_eq!(
        store.history("s").unwrap(),
        [Message::text(Role::User, "prompt")]
    );
    assert_eq!(store.replay("s", 0).unwrap().len(), 1);
    store.abandon("s", "wrong");
    assert_eq!(
        store.begin_run("s", "new", "retry").unwrap_err().code,
        "session_busy"
    );
    store.abandon("s", "old");
    connection
        .execute_batch("DROP TRIGGER reject_event")
        .unwrap();
    assert_eq!(store.begin_run("s", "new", "retry").unwrap().seq, 3);
    assert_eq!(store.replay("s", 1).unwrap()[0].kind, "run.interrupted");
}

#[test]
fn recovers_after_writer_process_exits_without_destructors() {
    const CHILD_DB: &str = "ATHENA_STORAGE_TEST_CHILD_DB";
    if let Some(path) = std::env::var_os(CHILD_DB) {
        let db = Store::open(std::path::Path::new(&path)).unwrap();
        db.begin_run("s", "terminated", "unanswered").unwrap();
        std::process::exit(0);
    }
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/native.db");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "recovers_after_writer_process_exits_without_destructors",
        ])
        .env(CHILD_DB, &db)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reopened = Store::open_existing(&db).unwrap();
    assert_eq!(
        reopened.begin_run("s", "resumed", "try again").unwrap().seq,
        3
    );
    assert_eq!(reopened.replay("s", 1).unwrap()[0].kind, "run.interrupted");
}
