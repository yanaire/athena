use athena_storage::{book::BookLevel, DesktopStore};
use serde_json::json;

#[test]
fn knowledge_decisions_are_ordered_immutable_and_project_scoped() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("private/study.db");
    let store = DesktopStore::open(&db, None).unwrap();
    for project in ["project", "other"] {
        store.create_project(project, project).unwrap();
        store
            .publish(
                project,
                "experiment-plan.json",
                "application/json",
                None,
                b"{}",
            )
            .unwrap();
    }
    let evidence = json!({"run":"attempt"});
    let record = |level, note| store.record_book_decision("project", 1, level, &evidence, note);
    assert_eq!(
        record(BookLevel::Verified, "").unwrap_err().code,
        "promotion_order"
    );
    record(BookLevel::Observation, "").unwrap();
    record(BookLevel::Verified, "second run checked").unwrap();
    record(BookLevel::Verified, "second run checked").unwrap();
    assert_eq!(
        record(BookLevel::Verified, "replacement").unwrap_err().code,
        "decision_conflict"
    );
    assert_eq!(
        record(BookLevel::Convention, "").unwrap_err().code,
        "invalid_note"
    );
    record(BookLevel::Convention, "adopt for this protocol").unwrap();
    assert!(store.book_history("other", 1).unwrap().is_empty());
    assert!(store.book_history("project", 2).is_err());
    drop(store);
    let restored = DesktopStore::open(&db, None).unwrap();
    let entries = restored.book_history("project", 1).unwrap();
    assert_eq!(
        entries.iter().map(|row| row.level).collect::<Vec<_>>(),
        ["observation", "verified", "convention"]
    );
    assert_eq!(entries[1].evidence, evidence);
}
