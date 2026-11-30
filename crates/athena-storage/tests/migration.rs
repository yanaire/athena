use athena_storage::{
    migration::{snapshot, validate},
    Store,
};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

#[cfg(windows)]
#[path = "support/windows_shm.rs"]
mod windows_shm;

const SOURCE: &str = "workspace #100%20.sqlite";
const CHILD_SOURCE: &str = "ATHENA_MIGRATION_TEST_SOURCE";
const CHILD_DESTINATION: &str = "ATHENA_MIGRATION_TEST_DESTINATION";
const RECEIPT: &str = "SNAPSHOT_RECEIPT=";

const LEGACY: &str = include_str!("fixtures/workspace-de1b590.sql");

fn private_fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("private");
    // Provision the same user-owned directory required by production capture.
    Store::open(&directory.join("native.sqlite")).unwrap();
    (temp, directory)
}

fn source_bytes(directory: &Path) -> [Vec<u8>; 3] {
    let shm = directory.join(format!("{SOURCE}-shm"));
    [
        fs::read(directory.join(SOURCE)).unwrap(),
        fs::read(directory.join(format!("{SOURCE}-wal"))).unwrap(),
        {
            #[cfg(windows)]
            let bytes = windows_shm::read(&shm);
            #[cfg(not(windows))]
            let bytes = fs::read(shm).unwrap();
            bytes
        },
    ]
}

// The original schema above is from de1b590, before project-wide record lookups.
const PROJECT_KIND_INDEX: &str =
    "CREATE INDEX records_project_kind ON records(project_id,kind,sequence);";

fn legacy(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(LEGACY).unwrap();
    db.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    db
}

fn insert_scope(db: &Connection, id: &str) {
    db.execute("INSERT INTO projects VALUES (?1,'{}')", [id])
        .unwrap();
    db.execute("INSERT INTO sessions VALUES (?1,?1,'{}')", [id])
        .unwrap();
    db.execute(
        "INSERT INTO records (kind,id,project_id,session_id,body) VALUES ('run',?1,?1,?1,?2)",
        params![id, "{}"],
    )
    .unwrap();
}

fn capture_separate_process(test_name: &str, source: &Path, destination: &Path) -> Value {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(CHILD_SOURCE, source)
        .env(CHILD_DESTINATION, destination)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    serde_json::from_str(
        stdout
            .lines()
            .find_map(|line| line.strip_prefix(RECEIPT))
            .unwrap(),
    )
    .unwrap()
}

fn maybe_capture_child() {
    if let (Some(source), Some(destination)) = (
        std::env::var_os(CHILD_SOURCE),
        std::env::var_os(CHILD_DESTINATION),
    ) {
        let receipt = snapshot(Path::new(&source), Path::new(&destination)).unwrap();
        println!("{RECEIPT}{}", serde_json::to_string(&receipt).unwrap());
        process::exit(0);
    }
}

#[test]
fn online_backup_copies_committed_wal_without_mutating_source_files() {
    maybe_capture_child();
    let (_temp, directory) = private_fixture();
    let source = directory.join(SOURCE);
    let destination = directory.join("backup.sqlite");
    let mut writer = legacy(&source);
    writer
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let committed = writer.transaction().unwrap();
    insert_scope(&committed, "committed");
    committed.commit().unwrap();

    let uncommitted = writer.transaction().unwrap();
    insert_scope(&uncommitted, "uncommitted");
    let originals = source_bytes(&directory);
    let receipt = capture_separate_process(
        "online_backup_copies_committed_wal_without_mutating_source_files",
        &source,
        &destination,
    );
    assert_eq!(receipt["counts"]["projects"], 1);
    assert_eq!(receipt["counts"]["sessions"], 1);
    assert_eq!(receipt["counts"]["records"], 1);
    assert_eq!(originals, source_bytes(&directory));
    assert_eq!(
        serde_json::to_value(validate(&destination, receipt["sha256"].as_str().unwrap()).unwrap())
            .unwrap(),
        receipt
    );
    let reopened = Connection::open(&destination).unwrap();
    assert_eq!(
        reopened
            .query_row("SELECT id FROM projects", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "committed"
    );
    uncommitted.rollback().unwrap();
}

#[test]
fn snapshot_remains_consistent_while_other_process_commits() {
    maybe_capture_child();
    let (_temp, directory) = private_fixture();
    let path = directory.join(SOURCE);
    let archive = directory.join("backup.sqlite");
    let mut writer = legacy(&path);
    let initial = writer.transaction().unwrap();
    insert_scope(&initial, "initial");
    initial.commit().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    let (started, ready) = mpsc::sync_channel(0);
    let thread = thread::spawn(move || {
        let mut index = 0;
        while !signal.load(Ordering::Acquire) {
            let tx = writer.transaction().unwrap();
            insert_scope(&tx, &index.to_string());
            tx.commit().unwrap();
            index += 1;
            if index == 1 {
                started.send(()).unwrap();
            }
            thread::sleep(Duration::from_millis(2));
        }
        index
    });
    ready.recv().unwrap();
    let receipt = capture_separate_process(
        "snapshot_remains_consistent_while_other_process_commits",
        &path,
        &archive,
    );
    stop.store(true, Ordering::Release);
    let committed = thread.join().unwrap();
    let count = receipt["counts"]["projects"].as_u64().unwrap();
    assert!(committed > 0);
    assert!(count > 0 && count <= committed + 1);
    assert_eq!(receipt["counts"]["sessions"], count);
    assert_eq!(receipt["counts"]["records"], count);
}

#[test]
fn closed_workspace_is_supported_and_fresh_destination_and_hash_are_enforced() {
    let (_temp, directory) = private_fixture();
    let source = directory.join(SOURCE);
    let destination = directory.join("backup.sqlite");
    let wal = directory.join(format!("{SOURCE}-wal"));
    let shm = directory.join(format!("{SOURCE}-shm"));
    let db = legacy(&source);
    insert_scope(&db, "project");
    drop(db);
    let original = fs::read(&source).unwrap();
    assert!(!wal.exists());
    assert!(!shm.exists());
    assert_eq!(snapshot(&source, &wal).unwrap_err().code, "snapshot_path");
    assert!(!wal.exists());

    let receipt = serde_json::to_value(snapshot(&source, &destination).unwrap()).unwrap();
    assert_eq!(receipt["counts"]["projects"], 1);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert!(!wal.exists());
    assert!(!shm.exists());
    let bytes = fs::read(&destination).unwrap();
    assert_eq!(
        snapshot(&source, &destination).unwrap_err().code,
        "snapshot_exists"
    );
    assert_eq!(fs::read(&destination).unwrap(), bytes);
    let digest = receipt["sha256"].as_str().unwrap();

    let db = Connection::open(&destination).unwrap();
    db.execute("UPDATE projects SET body='{\"name\":\"modified\"}'", [])
        .unwrap();
    drop(db);
    assert_eq!(
        validate(&destination, digest).unwrap_err().code,
        "snapshot_digest_mismatch"
    );

    let foreign = directory.join("unrelated.sqlite");
    let db = Connection::open(&foreign).unwrap();
    db.execute("CREATE TABLE unrelated(id TEXT PRIMARY KEY) STRICT", [])
        .unwrap();
    drop(db);
    let unpublished = directory.join("unpublished.sqlite");
    assert_eq!(
        snapshot(&foreign, &unpublished).unwrap_err().code,
        "unsupported_legacy_schema"
    );
    assert!(!unpublished.exists());
}

#[test]
fn snapshots_known_pre_upgrade_and_indexed_layouts_without_upgrading_the_source() {
    let (_temp, directory) = private_fixture();
    let mut digests = Vec::new();
    for (case, indexed) in [("parent", false), ("indexed", true)] {
        let path = directory.join(format!("{case}.sqlite"));
        let archive = directory.join(format!("{case}.backup.sqlite"));
        let db = legacy(&path);
        if indexed {
            db.execute_batch(PROJECT_KIND_INDEX).unwrap();
        }
        insert_scope(&db, "original");
        drop(db);
        let original = fs::read(&path).unwrap();
        let receipt = serde_json::to_value(snapshot(&path, &archive).unwrap()).unwrap();
        let verified =
            serde_json::to_value(validate(&archive, receipt["sha256"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt, verified);
        assert_eq!(original, fs::read(&path).unwrap());
        assert_eq!(receipt["counts"]["sessions"], 1);
        let restored = Connection::open(&archive).unwrap();
        let has_index: bool = restored
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='records_project_kind')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_index, indexed);
        digests.push(receipt["schemaSha256"].clone());
    }
    assert_ne!(digests[0], digests[1]);
    let db = directory.join("unknown.sqlite");
    let conn = legacy(&db);
    conn.execute_batch("CREATE INDEX unrelated ON records(id)")
        .unwrap();
    drop(conn);
    assert_eq!(
        snapshot(&db, &directory.join("unknown.backup"))
            .unwrap_err()
            .code,
        "unsupported_legacy_schema"
    );
}
