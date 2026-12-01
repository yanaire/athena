use athena_storage::DesktopStore;
use sha2::{Digest, Sha256};
const TREE: &str = r#"{"type":"session","version":3,"cwd":"/example","id":"session","timestamp":"2025-02-01T00:00:00Z"}
{"type":"message","message":{"role":"user","content":"synthetic question"},"parentId":null,"id":"p","timestamp":"2025-02-01T00:01:00Z"}
{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"first answer"}]},"parentId":"p","id":"a","timestamp":"2025-02-01T00:02:00Z"}
{"type":"custom","id":"b","parentId":"p","timestamp":"2025-02-01T00:03:00Z","data":{"synthetic":true}}
"#;

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

#[test]
fn original_pi_branches_round_trip_without_overwriting_or_crossing_projects() {
    let dir = tempfile::tempdir().unwrap();
    let private = dir.path().join("private");
    let path = private.join("core.db");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("p", "p").unwrap();
    store.create_project("q", "q").unwrap();
    let sha = digest(TREE);
    assert!(store
        .import_pi_tree("p", &digest("changed"), TREE.as_bytes())
        .is_err());
    let receipt = store.import_pi_tree("p", &sha, TREE.as_bytes()).unwrap();
    assert_eq!(
        (receipt.entries, receipt.messages, receipt.leaves),
        (3, 2, 2)
    );
    assert_eq!(
        store.import_pi_tree("p", &sha, TREE.as_bytes()).unwrap(),
        receipt
    );
    for malformed in [
        TREE.replace("\"parentId\":\"p\"", "\"parentId\":\"cycle\""),
        TREE.replace("\"id\":\"b\"", "\"id\":\"a\""),
        TREE.replace("\"version\":3", "\"version\":4"),
    ] {
        assert_eq!(
            store
                .import_pi_tree("p", &digest(&malformed), malformed.as_bytes())
                .unwrap_err()
                .code,
            "invalid_pi_tree"
        );
    }
    drop(store);
    let restored = DesktopStore::open(&path, None).unwrap();
    let out = private.join("restored.jsonl");
    assert!(restored
        .restore_pi_tree("q", "session", &sha, &out)
        .is_err());
    assert!(!out.exists());
    assert_eq!(
        restored
            .restore_pi_tree("p", "session", &sha, &out)
            .unwrap(),
        receipt
    );
    assert_eq!(std::fs::read_to_string(&out).unwrap(), TREE);
    assert!(restored
        .restore_pi_tree("p", "session", &sha, &out)
        .is_err());
    rusqlite::Connection::open(path)
        .unwrap()
        .execute("UPDATE pi_tree_backups SET body=x'ff'", [])
        .unwrap();
    let alternate = private.join("fail.jsonl");
    assert!(restored
        .restore_pi_tree("p", "session", &sha, &alternate)
        .is_err());
    assert!(!alternate.exists());
    assert_eq!(
        restored
            .import_pi_tree("p", &sha, TREE.as_bytes())
            .unwrap_err()
            .code,
        "integrity_error"
    );
}
