use athena_storage::DesktopStore;
use std::{
    sync::{Arc, Barrier},
    thread,
};

#[test]
fn reminder_receipts_are_project_scoped_and_resume_from_a_cursor_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("one", "One").unwrap();
    store.create_project("two", "Two").unwrap();
    let schedule = store
        .create_reminder("one", "a", "Check the draft", 20, 100)
        .unwrap();
    store
        .create_reminder("two", "b", "Check notes", 5, 100)
        .unwrap();
    assert_eq!(schedule.next_due_at, 120);
    assert!(!store.disable_reminder("two", "a").unwrap());
    assert_eq!(
        store.reminder_schedules("unknown").unwrap_err().code,
        "project_not_found"
    );
    assert!(store.record_due_reminders(104).unwrap().is_empty());
    let receipts = store.record_due_reminders(120).unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0].due_at, 105);
    assert_eq!(receipts[1].due_at, 120);
    let only_one = store.reminders("one", 0).unwrap();
    assert_eq!(only_one.reminders.len(), 1);
    assert_eq!(only_one.reminders[0].message, "Check the draft");
    let cursor = only_one.next_cursor;
    assert!(store.disable_reminder("two", "b").unwrap());
    drop(store);

    let reopened = DesktopStore::open_existing(&path).unwrap();
    let overdue = reopened.record_due_reminders(203).unwrap();
    assert_eq!(overdue.len(), 1);
    assert_eq!(overdue[0].due_at, 140);
    assert_eq!(overdue[0].recorded_at, 203);
    assert_eq!(
        reopened.reminder_schedules("one").unwrap()[0].next_due_at,
        220
    );
    assert!(reopened.record_due_reminders(203).unwrap().is_empty());
    assert!(!reopened.reminder_schedules("two").unwrap()[0].enabled);
    assert_eq!(
        reopened.reminders("one", cursor).unwrap().reminders[0].seq,
        overdue[0].seq
    );
    assert_eq!(reopened.reminders("two", 0).unwrap().reminders.len(), 1);
}

#[test]
fn two_scheduler_ticks_commit_one_occurrence() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let first = DesktopStore::open(&path, None).unwrap();
    let second = DesktopStore::open_existing(&path).unwrap();
    first.create_project("project", "Project").unwrap();
    first
        .create_reminder("project", "schedule", "Review notes", 1, 0)
        .unwrap();
    let gate = Arc::new(Barrier::new(2));
    let worker_gate = Arc::clone(&gate);
    let worker = thread::spawn(move || {
        worker_gate.wait();
        second.record_due_reminders(1).unwrap().len()
    });
    gate.wait();
    let count = first.record_due_reminders(1).unwrap().len() + worker.join().unwrap();
    assert_eq!(count, 1);
    assert_eq!(first.reminders("project", 0).unwrap().reminders.len(), 1);
}
