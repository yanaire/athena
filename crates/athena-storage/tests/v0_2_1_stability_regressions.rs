use athena_core::{EngineError, Message, Role};
use athena_storage::{
    migration::{
        execute_workspace_migration, migration_status, plan_workspace_migration,
        rollback_workspace_migration, verify_workspace_migration, WorkspaceMigrationReceipt,
    },
    publication::Publication,
    DesktopStore,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, sync::Barrier, thread};
use tempfile::TempDir;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct Workspace {
    root: TempDir,
    db: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("native/workspace.sqlite");
        Self { root, db }
    }

    fn open(&self) -> DesktopStore {
        let helper = cfg!(windows).then(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../native/bin/windows-private-storage.exe")
        });
        DesktopStore::open(&self.db, helper).unwrap()
    }

    fn source(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap().join("legacy")
    }

    fn legacy(&self) -> Connection {
        fs::create_dir(self.source()).unwrap();
        let db = Connection::open(self.source().join("workspace.sqlite")).unwrap();
        db.execute_batch(include_str!("../src/migration/workspace-de1b590.sql"))
            .unwrap();
        db.execute(
            "INSERT INTO projects VALUES ('p', ?1)",
            [json!({"id":"p","name":"Legacy papers"}).to_string()],
        )
        .unwrap();
        db
    }

    fn import(&self, store: &DesktopStore) -> WorkspaceMigrationReceipt {
        let plan = plan_workspace_migration(&self.source()).unwrap();
        execute_workspace_migration(
            store,
            &self.source(),
            &self.root.path().join("backups"),
            &plan.plan_sha256,
            true,
        )
        .unwrap()
    }
}

fn metadata(db: &Connection, kind: &str, id: &str, body: Value) {
    let key = format!("papers.v1:{}", json!(["p", kind, id]));
    db.execute(
        "INSERT INTO metadata VALUES (?1, ?2)",
        params![key, body.to_string()],
    )
    .unwrap();
}

fn paper(db: &Connection, document: &str, versions: &[&str]) {
    metadata(
        db,
        "paper",
        document,
        json!({"id": document, "projectId": "p",
        "title": "Draft", "versions": versions}),
    );
}

fn revision(db: &Connection, doc: &str, id: &str, parent: Option<&str>, time: i64, text: &str) {
    metadata(
        db,
        "version",
        id,
        json!({"projectId": "p", "documentId": doc,
        "version": id, "baseVersion": parent, "createdAt": time, "text": text,
        "sha256": digest(text.as_bytes())}),
    );
}

fn single_paper(db: &Connection, doc: &str, id: &str, text: &str) {
    paper(db, doc, &[id]);
    revision(db, doc, id, None, 1, text);
}

fn manuscript(doc: &str) -> String {
    format!("manuscript-{}.md", &digest(doc.as_bytes())[..12])
}

fn assert_bytes(store: &DesktopStore, project: &str, name: &str, version: u64, expected: &[u8]) {
    let (receipt, bytes) = store.publication(project, name, version).unwrap();
    assert_eq!(receipt.sha256, digest(expected));
    assert_eq!(bytes, expected);
}

#[test]
fn legacy_paper_order_survives_a_missing_parent_and_reversed_clocks() {
    let workspace = Workspace::new();
    let db = workspace.legacy();
    // Legacy 'paper' metadata retains the intended order even if a revision row is missing.
    paper(&db, "thesis", &["z-first", "missing", "a-last"]);
    revision(&db, "thesis", "a-last", Some("missing"), 10, "Final");
    revision(&db, "thesis", "z-first", None, 20, "Original");
    drop(db);

    let store = workspace.open();
    workspace.import(&store);
    let project = &store.selection().unwrap().projects[0].id;
    assert_eq!(
        store
            .publications_page(project, None)
            .unwrap()
            .editions
            .len(),
        2
    );
    let name = manuscript("thesis");
    assert_bytes(&store, project, &name, 1, b"Original");
    assert_bytes(&store, project, &name, 2, b"Final");
}

#[test]
fn same_title_manuscripts_keep_independent_filenames_and_revision_numbers() {
    let workspace = Workspace::new();
    let db = workspace.legacy();
    paper(&db, "Draft", &["d1", "d2"]);
    revision(&db, "Draft", "d1", None, 1, "First");
    revision(&db, "Draft", "d2", Some("d1"), 2, "Edited");
    single_paper(&db, "draft", "other", "Independent");
    drop(db);

    let store = workspace.open();
    workspace.import(&store);
    let project = &store.selection().unwrap().projects[0].id;
    assert_eq!(
        store
            .publications_page(project, None)
            .unwrap()
            .editions
            .len(),
        3
    );
    assert_bytes(&store, project, &manuscript("Draft"), 1, b"First");
    assert_bytes(&store, project, &manuscript("Draft"), 2, b"Edited");
    assert_bytes(&store, project, &manuscript("draft"), 1, b"Independent");
}

#[test]
fn repeating_an_import_after_reopening_preserves_receipt_backup_and_editions() {
    let workspace = Workspace::new();
    single_paper(&workspace.legacy(), "thesis", "v1", "Imported");
    let store = workspace.open();
    let first = workspace.import(&store);
    assert!(!first.already_migrated);
    let project = store.selection().unwrap().projects[0].id.clone();
    drop(store);

    let store = workspace.open();
    let second = workspace.import(&store);
    assert!(second.already_migrated);
    assert_eq!(second.migration_id, first.migration_id);
    assert_eq!(second.backup_path, first.backup_path);
    assert_eq!(
        digest(&fs::read(&second.backup_path).unwrap()),
        first.backup_sha256
    );
    assert_eq!(
        fs::read_dir(workspace.root.path().join("backups"))
            .unwrap()
            .count(),
        1
    );
    assert_eq!(migration_status(&store).unwrap().runs.len(), 1);
    assert_eq!(store.selection().unwrap().projects.len(), 1);
    assert_eq!(
        store
            .publications_page(&project, None)
            .unwrap()
            .editions
            .len(),
        1
    );
    assert_bytes(&store, &project, &manuscript("thesis"), 1, b"Imported");
    verify_workspace_migration(&store, &second.migration_id).unwrap();
}

#[test]
fn rollback_preserves_import_and_new_native_edition_when_project_is_in_use() {
    let workspace = Workspace::new();
    single_paper(&workspace.legacy(), "thesis", "v1", "Imported");
    let store = workspace.open();
    let receipt = workspace.import(&store);
    let project = &store.selection().unwrap().projects[0].id;
    let name = manuscript("thesis");
    store
        .publish(project, &name, "text/markdown", None, b"New work")
        .unwrap();
    let rollback = rollback_workspace_migration(&store, &receipt.migration_id, true).unwrap_err();
    assert_eq!(rollback.code, "migration_in_use");
    drop(store);

    let store = workspace.open();
    let verified = verify_workspace_migration(&store, &receipt.migration_id).unwrap();
    assert_eq!(verified.status, "completed");
    assert_bytes(&store, project, &name, 1, b"Imported");
    assert_bytes(&store, project, &name, 2, b"New work");
}

#[test]
fn publication_reads_reject_same_length_corruption_and_preserve_other_editions() {
    let workspace = Workspace::new();
    let store = workspace.open();
    store.create_project("p", "Project").unwrap();
    for bytes in [b"first", b"later"] {
        store
            .publish("p", "draft.md", "text/markdown", None, bytes)
            .unwrap();
    }
    drop(store);
    let changed = Connection::open(&workspace.db).unwrap().execute(
        "UPDATE native_publications SET bytes=?1 WHERE project='p' AND name='draft.md' AND version=2",
        [b"wrong".as_slice()]).unwrap();
    assert_eq!(changed, 1);
    let store = workspace.open();
    assert_eq!(
        store.publication("p", "draft.md", 2).unwrap_err().code,
        "integrity_error"
    );
    assert_bytes(&store, "p", "draft.md", 1, b"first");
}

#[test]
fn concurrent_publishers_claim_distinct_versions_of_the_same_filename() {
    let workspace = Workspace::new();
    let a = workspace.open();
    a.create_project("p", "Project").unwrap();
    let b = workspace.open();
    let start = Barrier::new(2);
    let write = |store: &DesktopStore, bytes: &[u8]| {
        start.wait();
        store
            .publish("p", "draft.md", "text/markdown", None, bytes)
            .unwrap()
    };
    let (first, second) = thread::scope(|scope| {
        let worker = scope.spawn(|| write(&a, b"Alpha"));
        let second = write(&b, b"Beta");
        (worker.join().unwrap(), second)
    });
    let mut versions = [first.version, second.version];
    versions.sort_unstable();
    assert_eq!(versions, [1, 2]);
    drop((a, b));
    let store = workspace.open();
    assert_bytes(&store, "p", "draft.md", first.version, b"Alpha");
    assert_bytes(&store, "p", "draft.md", second.version, b"Beta");
}

#[test]
fn cancelled_bundle_leaves_previous_edition_and_retry_commits_both_files() {
    let workspace = Workspace::new();
    let store = workspace.open();
    store.create_project("p", "Project").unwrap();
    let original = store
        .publish("p", "draft.md", "text/markdown", None, b"Original")
        .unwrap();
    let bundle = [
        Publication {
            name: "draft.md",
            media_type: "text/markdown",
            bytes: b"Revised",
        },
        Publication {
            name: "results.csv",
            media_type: "text/csv",
            bytes: b"x\n1\n",
        },
    ];
    let error = store
        .publish_bundle_checked("p", None, &bundle, || {
            Err(EngineError::new(
                "cancelled",
                "Export cancelled before commit",
            ))
        })
        .unwrap_err();
    assert_eq!(error.code, "cancelled");
    drop(store);

    let store = workspace.open();
    assert_eq!(
        store.publications_page("p", None).unwrap().editions,
        [original]
    );
    assert_bytes(&store, "p", "draft.md", 1, b"Original");
    store.publish_bundle("p", None, &bundle).unwrap();
    assert_bytes(&store, "p", "draft.md", 2, b"Revised");
    assert_bytes(&store, "p", "results.csv", 1, b"x\n1\n");
}

#[test]
fn restart_recovers_an_unfinished_run_once_and_keeps_committed_history() {
    let workspace = Workspace::new();
    let store = workspace.open();
    let journal = store.journal();
    journal.begin_run("s", "done", "Keep").unwrap();
    let answer = Message::text(Role::Assistant, "Saved");
    journal
        .complete("s", "done", std::slice::from_ref(&answer), &json!({}))
        .unwrap();
    let start = journal.begin_run("s", "lost", "Abandoned").unwrap();
    drop(store);

    let store = workspace.open();
    let journal = store.journal();
    journal.begin_run("s", "new", "Resume").unwrap();
    journal.complete("s", "new", &[], &json!({})).unwrap();
    drop(store);

    let store = workspace.open();
    let events = store.journal().replay("s", start.seq).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.run_id.as_str(), e.kind.as_str()))
            .collect::<Vec<_>>(),
        [
            ("lost", "run.interrupted"),
            ("new", "run.started"),
            ("new", "run.completed")
        ]
    );
    assert_eq!(
        store.journal().history("s").unwrap(),
        [
            Message::text(Role::User, "Keep"),
            answer,
            Message::text(Role::User, "Resume")
        ]
    );
}
