use athena_storage::{measurement::PLAN_NAME, DesktopStore};

#[test]
fn measurement_rolls_back_publication_and_due_date_on_receipt_failure() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("private/measurement.sqlite");
    let first = DesktopStore::open(&db, None).unwrap();
    first.create_project("p", "Project").unwrap();
    let plan = first
        .publish("p", PLAN_NAME, "application/json", None, b"{}")
        .unwrap();
    let job = first
        .create_measurement_schedule("p", "one", &plan, 10, 0)
        .unwrap();
    let second = DesktopStore::open_existing(&db).unwrap();
    let stale = second.due_measurements(Some("p"), 45).unwrap().remove(0);
    let sql = rusqlite::Connection::open(&db).unwrap();
    sql.execute_batch(
        "CREATE TRIGGER fail_measurement BEFORE INSERT ON native_measurement_occurrences
         BEGIN SELECT RAISE(ABORT, 'fixture insert failure'); END;",
    )
    .unwrap();

    let failed = first.settle_measurement(&job, 45, Ok(b"{}")).unwrap_err();
    assert_eq!(failed.code, "storage_error");
    assert_eq!(first.measurement_schedules("p").unwrap()[0].next_due_at, 10);
    assert!(first
        .measurement_occurrences("p", 0)
        .unwrap()
        .occurrences
        .is_empty());
    assert!(first
        .publication("p", "scheduled-statistics-one-10.json", 1)
        .is_err());

    sql.execute_batch("DROP TRIGGER fail_measurement;").unwrap();
    assert!(first
        .settle_measurement(&job, 45, Ok(b"{}"))
        .unwrap()
        .is_some());
    assert!(second
        .settle_measurement(&stale, 45, Ok(b"{}"))
        .unwrap()
        .is_none());
    assert_eq!(
        second.measurement_schedules("p").unwrap()[0].next_due_at,
        50
    );
    assert_eq!(
        second
            .measurement_occurrences("p", 0)
            .unwrap()
            .occurrences
            .len(),
        1
    );
    assert!(second
        .publication("p", "scheduled-statistics-one-10.json", 2)
        .is_err());

    let impending = second.due_measurements(Some("p"), 50).unwrap().remove(0);
    assert!(first.disable_measurement_schedule("p", "one").unwrap());
    assert!(second
        .settle_measurement(&impending, 50, Ok(b"{}"))
        .unwrap()
        .is_none());
}
