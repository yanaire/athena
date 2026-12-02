#[cfg(unix)]
use super::capture;
use super::{detect, read, sha};
#[cfg(unix)]
use crate::migration;
use rusqlite::{params, Connection};
use serde_json::json;
use std::{fs, path::Path};

fn open_fixture(root: &Path) -> Connection {
    let database = Connection::open(root.join("workspace.sqlite")).unwrap();
    database
        .execute_batch(include_str!("../../workspace-de1b590.sql"))
        .unwrap();
    for id in ["p", "q"] {
        database
            .execute(
                "INSERT INTO projects VALUES (?1,?2)",
                params![id, json!({"id":id,"name":id}).to_string()],
            )
            .unwrap();
    }
    database.execute("INSERT INTO sessions VALUES ('s','p',?1)", [
        json!({"id":"s","projectId":"p","title":"Experiment","profileId":"profile","transcript":"A retained transcript."}).to_string(),
    ]).unwrap();
    database
}

#[test]
fn source_detection_and_plan_confine_files_and_find_unreferenced_trees() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert!(!detect(root).unwrap().detected);
    assert!(detect(&root.join("absent"))
        .unwrap()
        .source_fingerprint
        .is_none());
    let database = open_fixture(root);
    fs::write(root.join("auth.json"), "UNPARSED_TEST_CREDENTIAL").unwrap();
    for directory in ["sessions/nested", "attachments", "projects/q"] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    let tree = concat!(
        "{\"type\":\"session\",\"version\":3,\"id\":\"s\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":\".\"}\n",
        "{\"type\":\"message\",\"id\":\"u\",\"parentId\":null,\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"Result\"}}\n",
    );
    fs::write(root.join("sessions/nested/result.jsonl"), tree).unwrap();
    let asset = b"value\n42\n";
    let digest = sha(asset);
    for (id, path) in [
        ("allowed", "attachments/result.csv"),
        ("other", "projects/q/result.csv"),
    ] {
        fs::write(root.join(path), asset).unwrap();
        database.execute("INSERT INTO records(kind,id,project_id,session_id,body) VALUES ('file',?1,'p','s',?2)",
            params![id, json!({"id":id,"projectId":"p","sessionId":"s","name":"result.csv","mimeType":"text/csv","bytes":asset.len(),"sha256":digest,"path":path}).to_string()]).unwrap();
    }
    database.execute("INSERT INTO records(kind,id,project_id,session_id,body) VALUES ('research_evidence','e','p','s',?1)", [
        json!({"id":"e","projectId":"p","sessionId":"s","value":{"id":"e","title":"Evidence note","summary":"Evidence summary.","apiKey":"UNEXPORTED_TEST_KEY"}}).to_string(),
    ]).unwrap();

    let detected = detect(root).unwrap();
    assert!(detected.source_fingerprint.is_some());
    assert_eq!(detected.inventory["credential_configuration"], 1);
    let captured = read(root).unwrap();
    assert_eq!(captured.plan.counts.branches, 1);
    assert_eq!(captured.plan.counts.artifacts, 1);
    assert_eq!(captured.notes[0].body, "Evidence summary.");
    assert!(captured
        .archives
        .iter()
        .all(|archive| !archive.redacted_body.contains("UNEXPORTED_TEST_KEY")));
    assert!(
        captured
            .archives
            .iter()
            .filter(|archive| archive.category == "conversation_transcript"
                || archive.category == "session_settings")
            .map(|archive| &archive.source_id)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == 2
    );
    let first_hash = captured.plan.plan_sha256;
    fs::write(root.join("attachments/result.csv"), b"value\n43\n").unwrap();
    let changed = read(root).unwrap();
    assert_eq!(changed.plan.counts.artifacts, 0);
    assert_ne!(changed.plan.plan_sha256, first_hash);
}

#[cfg(unix)]
#[test]
fn source_wal_plan_matches_verified_snapshot_and_skips_symlinks() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let _writer = open_fixture(root);
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(root.join("sessions")).unwrap();
    fs::write(outside.path().join("tree.jsonl"), b"outside").unwrap();
    symlink(outside.path(), root.join("sessions/outside")).unwrap();

    let original = read(root).unwrap().plan;
    let staged = root.join("fixture-snapshot.sqlite");
    let receipt = migration::snapshot(&root.join("workspace.sqlite"), &staged).unwrap();
    let verified =
        migration::verified_snapshot(&staged, &receipt.sha256, |db, _| capture(db, root))
            .unwrap()
            .plan;
    assert_eq!(json!(original), json!(verified));
    assert_eq!(original.counts.branches, 0);
}
