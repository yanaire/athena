use athena_storage::{
    migration::{
        detect_legacy_workspace, execute_workspace_migration, list_legacy_archive,
        migration_status, plan_workspace_migration, rollback_workspace_migration,
        verify_workspace_migration,
    },
    DesktopStore,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};

const LEGACY: &str = include_str!("../src/migration/workspace-de1b590.sql");
const FILE: &[u8] = b"time,reading\n0,1\n";
const SECRET: &str = "fixture-private-credential-001";

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct Fixture {
    _root: tempfile::TempDir,
    source: PathBuf,
    destination: PathBuf,
    backups: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().canonicalize().unwrap().join("legacy");
        fs::create_dir(&source).unwrap();
        Self {
            destination: root.path().join("native/workspace.sqlite"),
            backups: root.path().join("backups"),
            source,
            _root: root,
        }
    }

    fn legacy(&self) -> Connection {
        let db = Connection::open(self.source.join("workspace.sqlite")).unwrap();
        db.execute_batch(LEGACY).unwrap();
        db
    }

    fn store(&self) -> DesktopStore {
        DesktopStore::open(
            &self.destination,
            cfg!(windows).then(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../native/bin/windows-private-storage.exe")
            }),
        )
        .unwrap()
    }

    fn data(&self) -> Connection {
        Connection::open(&self.destination).unwrap()
    }

    fn populate(&self) {
        let db = self.legacy();
        db.execute(
            "INSERT INTO projects VALUES ('p', ?1)",
            [json!({"id":"p","name":"Legacy lab"}).to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO sessions VALUES ('s', 'p', ?1)",
            [
                json!({"id":"s","projectId":"p","title":"Research discussion",
                "sessionFile":"sessions/conversation.jsonl"})
                .to_string(),
            ],
        )
        .unwrap();
        fs::create_dir(self.source.join("sessions")).unwrap();
        let timestamp = "2026-10-01T00:00:00.000Z";
        let tree = [
            json!({"type":"session","version":3,"id":"s","cwd":"/legacy","timestamp":timestamp}),
            json!({"type":"message","id":"a","parentId":null,"timestamp":timestamp,
                "message":{"role":"user","content":format!("Discuss measurements. api_key={SECRET}")}}),
            json!({"type":"message","id":"b","parentId":"a","timestamp":timestamp,
                "message":{"role":"assistant","content":"Branch one"}}),
            json!({"type":"message","id":"c","parentId":"a","timestamp":timestamp,
                "message":{"role":"assistant","content":"Branch two"}}),
        ];
        fs::write(
            self.source.join("sessions/conversation.jsonl"),
            tree.map(|item| item.to_string()).join("\n"),
        )
        .unwrap();
        fs::create_dir(self.source.join("attachments")).unwrap();
        fs::create_dir(self.source.join("files")).unwrap();
        fs::write(self.source.join("files/observations.csv"), FILE).unwrap();
        fs::write(
            self.source.join("auth.json"),
            format!(r#"{{"key":"{SECRET}"}}"#),
        )
        .unwrap();

        record(
            &db,
            "artifact",
            "edition",
            json!({"path":"files/observations.csv","name":"observations.csv",
            "bytes":FILE.len(),"sha256":sha(FILE),"mimeType":"text/csv"}),
        );
        record(
            &db,
            "agent",
            "lab-bot",
            json!({"name":"Lab assistant","role":"reviewer",
            "instructions":format!("Check all figures. password={SECRET}"),"memory":"Recall calibration."}),
        );
        record(
            &db,
            "note",
            "notes",
            json!({"title":"Calibration","text":"Calibrate before recording."}),
        );
        record(
            &db,
            "mcp_server",
            "mcp",
            json!({"name":"Local extension","endpoint":"https://localhost/",
            "token":SECRET,"enabled":true}),
        );
        record(
            &db,
            "permission_grant",
            "grant",
            json!({"capability":"run_command","enabled":true}),
        );
        record(
            &db,
            "schedule",
            "schedule",
            json!({"message":"Inspect data","intervalSeconds":60,"nextDueAt":1}),
        );
        record(
            &db,
            "unrecognized",
            "historical",
            json!({"name":"Source annotation",
            "description":format!("A note about calibration. refresh_token={SECRET}"), "token":SECRET}),
        );
        db.execute(
            "INSERT INTO metadata VALUES('provider_profile:old',?1)",
            [json!({"id":"old","provider":"openai-compatible","name":"Lab provider","endpoint":"https://example.test/v1",
                "authMode":"api_key","apiKey":SECRET,"modelId":"lab-model"}).to_string()],
        )
        .unwrap();
    }
}

fn record(db: &Connection, kind: &str, id: &str, mut body: Value) {
    body["projectId"] = json!("p");
    body["sessionId"] = json!("s");
    body["id"] = json!(id);
    db.execute(
        "INSERT INTO records(kind,id,project_id,session_id,body) VALUES(?1,?2,'p','s',?3)",
        params![kind, id, body.to_string()],
    )
    .unwrap();
}

#[test]
fn absent_and_malformed_legacy_sources_leave_destination_untouched() {
    let fixture = Fixture::new();
    assert!(!detect_legacy_workspace(&fixture.source).unwrap().detected);
    assert!(
        !detect_legacy_workspace(&fixture.source.join("missing"))
            .unwrap()
            .detected
    );
    let db = Connection::open(fixture.source.join("workspace.sqlite")).unwrap();
    db.execute("CREATE TABLE projects(id TEXT)", []).unwrap();
    assert!(plan_workspace_migration(&fixture.source).is_err());
    assert!(!fixture.destination.exists());
    assert!(!fixture.backups.exists());
}

#[test]
fn approved_import_is_verified_idempotent_and_reversible() {
    let fixture = Fixture::new();
    fixture.populate();
    let legacy_db = fixture.source.join("workspace.sqlite");
    let original = fs::read(&legacy_db).unwrap();
    assert!(detect_legacy_workspace(&fixture.source).unwrap().detected);
    let plan = plan_workspace_migration(&fixture.source).unwrap();
    assert_eq!(
        plan.plan_sha256,
        plan_workspace_migration(&fixture.source)
            .unwrap()
            .plan_sha256
    );
    assert_eq!(plan.counts.projects, 1);
    assert_eq!(plan.counts.conversations, 1);
    assert_eq!(plan.counts.branches, 2);
    assert_eq!(plan.counts.bots, 1);
    assert!(plan.counts.memory >= 1);
    assert_eq!(plan.counts.provider_profiles, 1);
    assert_eq!(plan.counts.artifacts, 1);
    assert_eq!(plan.counts.extensions, 1);
    assert_eq!(plan.counts.permission_grants, 1);
    assert_eq!(plan.counts.schedules, 1);
    assert!(!serde_json::to_string(&plan).unwrap().contains(SECRET));
    assert_eq!(fs::read(&legacy_db).unwrap(), original);
    assert!(!fixture.destination.exists());
    assert!(!fixture.backups.exists());

    let store = fixture.store();
    store.create_project("current", "Existing project").unwrap();
    let apply = |approve, hash: &str| {
        execute_workspace_migration(&store, &fixture.source, &fixture.backups, hash, approve)
    };
    assert_eq!(
        apply(false, &plan.plan_sha256).unwrap_err().code,
        "migration_approval_required"
    );
    assert_eq!(
        apply(true, &"0".repeat(64)).unwrap_err().code,
        "migration_plan_stale"
    );
    assert!(!fixture.backups.exists());

    let receipt = apply(true, &plan.plan_sha256).unwrap();
    assert_eq!(receipt.status, "completed");
    assert!(receipt.foreign_key_ok && receipt.quick_check_ok);
    assert_eq!(
        receipt.backup_sha256,
        sha(&fs::read(&receipt.backup_path).unwrap())
    );
    assert!(fs::metadata(&receipt.backup_path)
        .unwrap()
        .permissions()
        .readonly());
    assert_eq!(receipt.reauth_required[0].profile_name, "Lab provider");
    assert!(receipt
        .reapproval_required
        .iter()
        .all(|row| row.status == "disabled_pending_approval"));
    let repeat = apply(true, &plan.plan_sha256).unwrap();
    assert_eq!(repeat.migration_id, receipt.migration_id);
    assert!(repeat.already_migrated);
    assert_eq!(repeat.duplicates_created, 0);
    assert_eq!(fs::read_dir(&fixture.backups).unwrap().count(), 1);
    verify_workspace_migration(&store, &receipt.migration_id).unwrap();

    let data = fixture.data();
    let project: String = data
        .query_row(
            "SELECT id FROM desktop_projects WHERE name='Legacy lab'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let archive: String = data
        .query_row("SELECT session FROM pi_archive_branches LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let page = store.read_pi_archive(&project, &archive, 0, 10).unwrap();
    let archive = serde_json::to_string(&page).unwrap();
    assert!(archive.contains("Discuss measurements"));
    assert!(!archive.contains(SECRET));
    assert_eq!(
        store
            .publication(&project, "observations.csv", 1)
            .unwrap()
            .1,
        FILE
    );
    assert!(store
        .reminder_schedules(&project)
        .unwrap()
        .iter()
        .all(|item| !item.enabled));
    assert_eq!(
        data.query_row(
            "SELECT enabled FROM migration_quarantined_extensions",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        data.query_row("SELECT is_active FROM desktop_provider_profiles", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let legacy = list_legacy_archive(&store, &receipt.migration_id, 0, 1).unwrap();
    assert_eq!(legacy.items.len(), 1);
    let next = list_legacy_archive(&store, &receipt.migration_id, 1, 100).unwrap();
    assert!(
        next.items
            .iter()
            .any(|item| item.category == "unsupported_record")
            || legacy.items[0].category == "unsupported_record"
    );
    assert!(!serde_json::to_string(&next).unwrap().contains(SECRET));
    assert!(list_legacy_archive(&store, &receipt.migration_id, 0, 101).is_err());
    assert!(!fs::read(&fixture.destination)
        .unwrap()
        .windows(SECRET.len())
        .any(|w| w == SECRET.as_bytes()));

    assert_eq!(
        rollback_workspace_migration(&store, &receipt.migration_id, false)
            .unwrap_err()
            .code,
        "migration_approval_required"
    );
    let rolled_back = rollback_workspace_migration(&store, &receipt.migration_id, true).unwrap();
    assert_eq!(rolled_back.status, "rolled_back");
    let status = migration_status(&store).unwrap();
    assert_eq!(status.legacy_archive_count, 0);
    assert!(status.reauth_required.is_empty() && status.reapproval_required.is_empty());
    assert_eq!(store.selection().unwrap().projects.len(), 1);
    verify_workspace_migration(&store, &receipt.migration_id).unwrap();
    assert_eq!(fs::read(&legacy_db).unwrap(), original);
    assert_eq!(
        receipt.backup_sha256,
        sha(&fs::read(&receipt.backup_path).unwrap())
    );
}

#[test]
fn external_drift_and_integrity_failures_do_not_commit_any_native_import() {
    let fixture = Fixture::new();
    fixture.populate();
    let store = fixture.store();
    let planned = plan_workspace_migration(&fixture.source).unwrap();
    let artifact = fixture.source.join("files/observations.csv");
    fs::write(&artifact, b"changed after plan").unwrap();
    let execute = |hash: &str| {
        execute_workspace_migration(&store, &fixture.source, &fixture.backups, hash, true)
    };
    assert_eq!(
        execute(&planned.plan_sha256).unwrap_err().code,
        "migration_plan_stale"
    );
    assert!(!fixture.backups.exists());
    assert!(plan_workspace_migration(&fixture.source)
        .unwrap()
        .warnings
        .iter()
        .any(|message| message.contains("verified")));
    fs::write(artifact, FILE).unwrap();

    // Introduce a foreign-key violation outside the migration to force the final gate to reject.
    let data = fixture.data();
    data.execute_batch(
        "PRAGMA foreign_keys=OFF; INSERT INTO desktop_sessions(session,project,name)
         VALUES('orphan','missing','Preexisting corruption');",
    )
    .unwrap();
    assert_eq!(
        execute(&planned.plan_sha256).unwrap_err().code,
        "migration_integrity"
    );
    assert!(migration_status(&store).unwrap().runs.is_empty());
    assert!(store.selection().unwrap().projects.is_empty());
    assert_eq!(
        data.query_row("SELECT count(*) FROM desktop_sessions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn rollback_refuses_native_activity_without_partially_deleting_an_import() {
    let fixture = Fixture::new();
    fixture.populate();
    let store = fixture.store();
    let plan = plan_workspace_migration(&fixture.source).unwrap();
    let receipt = execute_workspace_migration(
        &store,
        &fixture.source,
        &fixture.backups,
        &plan.plan_sha256,
        true,
    )
    .unwrap();
    let selection = store.selection().unwrap();
    let session = selection
        .sessions
        .iter()
        .find(|row| row.name == "Research discussion")
        .unwrap();
    store
        .journal()
        .begin_run(&session.id, "new-native-run", "New work")
        .unwrap();
    let error = rollback_workspace_migration(&store, &receipt.migration_id, true).unwrap_err();
    assert_eq!(error.code, "migration_in_use");
    let status = migration_status(&store).unwrap();
    assert_eq!(status.runs[0].status, "completed");
    assert!(status.legacy_archive_count > 0);
    assert_eq!(
        store
            .publication(&session.project_id, "observations.csv", 1)
            .unwrap()
            .1,
        FILE
    );
}

#[test]
fn migration_keeps_distinct_manuscripts_separate_and_orders_revisions() {
    let fixture = Fixture::new();
    let db = fixture.legacy();
    db.execute(
        "INSERT INTO projects VALUES ('p', ?1)",
        [json!({"id":"p","name":"Manuscript lab"}).to_string()],
    )
    .unwrap();
    let doc_a_v1 = b"# Paper A v1\n";
    let doc_a_v2 = b"# Paper A v2\n";
    let doc_b_v1 = b"# Paper B v1\n";
    // Use keys that sort opposite to revision order ("a-ver-latest" < "z-ver-first").
    for (kind, id, body) in [
        (
            "doc",
            "doc-a",
            json!({
                "id": "doc-a",
                "projectId": "p",
                "versions": ["z-ver-first", "a-ver-latest"],
            }),
        ),
        (
            "version",
            "a-ver-latest",
            json!({
                "projectId": "p",
                "documentId": "doc-a",
                "version": "a-ver-latest",
                "baseVersion": "z-ver-first",
                "text": std::str::from_utf8(doc_a_v2).unwrap(),
                "sha256": sha(doc_a_v2),
            }),
        ),
        (
            "version",
            "z-ver-first",
            json!({
                "projectId": "p",
                "documentId": "doc-a",
                "version": "z-ver-first",
                "baseVersion": null,
                "text": std::str::from_utf8(doc_a_v1).unwrap(),
                "sha256": sha(doc_a_v1),
            }),
        ),
        (
            "version",
            "b-ver-only",
            json!({
                "projectId": "p",
                "documentId": "doc-b",
                "version": "b-ver-only",
                "baseVersion": null,
                "text": std::str::from_utf8(doc_b_v1).unwrap(),
                "sha256": sha(doc_b_v1),
            }),
        ),
    ] {
        let key = format!("papers.v1:{}", json!(["p", kind, id]));
        db.execute(
            "INSERT INTO metadata(key, body) VALUES (?1, ?2)",
            params![key, body.to_string()],
        )
        .unwrap();
    }

    let plan = plan_workspace_migration(&fixture.source).unwrap();
    assert_eq!(plan.counts.artifacts, 3);
    let store = fixture.store();
    let receipt = execute_workspace_migration(
        &store,
        &fixture.source,
        &fixture.backups,
        &plan.plan_sha256,
        true,
    )
    .unwrap();
    let verified = verify_workspace_migration(&store, &receipt.migration_id).unwrap();
    assert_eq!(verified.status, "completed");
    assert!(verified.foreign_key_ok && verified.quick_check_ok);

    let project_id = &store.selection().unwrap().projects[0].id;
    let doc_a_name = format!("manuscript-{}.md", &sha(b"doc-a")[..12]);
    let doc_b_name = format!("manuscript-{}.md", &sha(b"doc-b")[..12]);
    assert_ne!(doc_a_name, doc_b_name);
    assert_eq!(
        store.publication(project_id, &doc_a_name, 1).unwrap().1,
        doc_a_v1
    );
    assert_eq!(
        store.publication(project_id, &doc_a_name, 2).unwrap().1,
        doc_a_v2
    );
    assert!(store.publication(project_id, &doc_a_name, 3).is_err());
    assert_eq!(
        store.publication(project_id, &doc_b_name, 1).unwrap().1,
        doc_b_v1
    );
}

#[test]
fn reopened_import_uses_legacy_paper_order_when_a_middle_edition_is_unreadable() {
    let fixture = Fixture::new();
    let db = fixture.legacy();
    db.execute(
        "INSERT INTO projects VALUES ('p', ?1)",
        [json!({"id":"p","name":"Papers"}).to_string()],
    )
    .unwrap();
    let put = |kind, id, body: Value| {
        let key = format!("papers.v1:{}", json!(["p", kind, id]));
        db.execute(
            "INSERT INTO metadata VALUES (?1, ?2)",
            params![key, body.to_string()],
        )
        .unwrap();
    };
    // The legacy writer at de1b590 uses the 'paper' key and appends to versions.
    for (doc, revisions) in [
        ("alpha", vec!["first", "middle", "last"]),
        ("beta", vec!["only"]),
    ] {
        put(
            "paper",
            doc,
            json!({"id":doc, "projectId":"p", "title":"Draft", "versions":revisions}),
        );
    }
    for (doc, version, parent, day, content) in [
        ("alpha", "first", None, "03", "Original"),
        ("alpha", "middle", Some("first"), "02", "Unreadable"),
        ("alpha", "last", Some("middle"), "01", "Final"),
        ("beta", "only", None, "01", "Other manuscript"),
    ] {
        let digest = if version == "middle" {
            sha(b"before corruption")
        } else {
            sha(content.as_bytes())
        };
        put(
            "version",
            version,
            json!({
                "projectId":"p", "documentId":doc, "version":version, "baseVersion":parent,
                "createdAt":format!("2026-10-{day}T00:00:00.000Z"), "title":"Draft",
                "text":content, "sha256":digest,
            }),
        );
    }
    drop(db);

    let plan = plan_workspace_migration(&fixture.source).unwrap();
    assert_eq!(plan.counts.artifacts, 3);
    let import = |store: &DesktopStore| {
        execute_workspace_migration(
            store,
            &fixture.source,
            &fixture.backups,
            &plan.plan_sha256,
            true,
        )
        .unwrap()
    };
    let store = fixture.store();
    let receipt = import(&store);
    drop(store);

    let reopened = fixture.store();
    let repeat = import(&reopened);
    assert!(repeat.already_migrated);
    assert_eq!(repeat.migration_id, receipt.migration_id);
    verify_workspace_migration(&reopened, &receipt.migration_id).unwrap();
    let project = &reopened.selection().unwrap().projects[0].id;
    assert_eq!(
        reopened
            .publications_page(project, None)
            .unwrap()
            .editions
            .len(),
        3
    );
    for (doc, version, expected) in [
        ("alpha", 1, "Original"),
        ("alpha", 2, "Final"),
        ("beta", 1, "Other manuscript"),
    ] {
        let name = format!("manuscript-{}.md", &sha(doc.as_bytes())[..12]);
        let (edition, bytes) = reopened.publication(project, &name, version).unwrap();
        assert_eq!(bytes, expected.as_bytes());
        assert_eq!(edition.sha256, sha(expected.as_bytes()));
    }
}
