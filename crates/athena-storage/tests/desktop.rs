use athena_storage::{DesktopStore, Store};
use serde_json::json;

#[test]
fn project_setup_persists_and_rolls_back_with_its_starter_conversation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    let blank = store.create_project("blank", "Blank").unwrap();
    assert!(blank.selected_session_id.is_none());
    assert!(blank.projects[0].description.is_none());
    let created = store
        .create_project_with_setup(
            "research",
            "Study",
            Some("  First line\nSecond line  "),
            Some(("notes", "Research notes")),
        )
        .unwrap();
    assert_eq!(created.selected_project_id.as_deref(), Some("research"));
    assert_eq!(created.selected_session_id.as_deref(), Some("notes"));
    assert_eq!(created.sessions[0].name, "Research notes");
    assert!(store
        .create_project_with_setup(
            "duplicate",
            "Duplicate starter",
            Some("This must roll back"),
            Some(("notes", "Another notes")),
        )
        .is_err());
    assert_eq!(
        store
            .create_project_with_setup("invalid", "Invalid", Some("bad\0description"), None)
            .unwrap_err()
            .code,
        "invalid_project_description"
    );
    drop(store);

    let reopened = DesktopStore::open_existing(&path).unwrap();
    let selection = reopened.selection().unwrap();
    assert_eq!(selection.projects.len(), 2);
    assert_eq!(
        selection.projects[1].description.as_deref(),
        Some("First line\nSecond line")
    );
    assert_eq!(selection.selected_project_id.as_deref(), Some("research"));
    assert_eq!(selection.selected_session_id.as_deref(), Some("notes"));
    assert_eq!(
        reopened.storage_directory(),
        path.parent().unwrap().canonicalize().unwrap()
    );
}

#[test]
fn appearance_preferences_persist_without_a_project_and_reject_unknown_fields() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    assert!(store.appearance_preferences().unwrap().is_none());
    let mut encoded = json!({
        "theme": "dark",
        "textSize": "large",
        "reducedMotion": true,
        "defaultSideView": "research",
        "sendKey": "mod-enter"
    });
    let dark = serde_json::from_value(encoded.clone()).unwrap();
    store.save_appearance_preferences(&dark).unwrap();
    encoded["theme"] = json!("system");
    let system = serde_json::from_value(encoded.clone()).unwrap();
    store.save_appearance_preferences(&system).unwrap();
    drop(store);

    let reopened = DesktopStore::open_existing(&path).unwrap();
    assert_eq!(reopened.appearance_preferences().unwrap(), Some(system));
    encoded["filePath"] = json!("/tmp/file");
    assert!(
        serde_json::from_value::<athena_core::desktop::AppearancePreferences>(encoded).is_err()
    );
}

#[test]
fn appearance_updates_preserve_legacy_settings_and_merge_scoped_migration_dismissals() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let first = DesktopStore::open(&path, None).unwrap();
    let second = DesktopStore::open_existing(&path).unwrap();
    let mut legacy = json!({
        "theme":"dark", "textSize":"large", "reducedMotion":true,
        "defaultSideView":"research", "sendKey":"mod-enter"
    });
    first
        .save_appearance_preferences(&serde_json::from_value(legacy.clone()).unwrap())
        .unwrap();
    let restored = first.appearance_preferences().unwrap().unwrap();
    assert_eq!(restored.sidebar_collapsed, None);
    assert!(restored.dismissed_migration_fingerprints.is_empty());

    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let mut dismiss_a = legacy.clone();
    dismiss_a["sidebarCollapsed"] = json!(true);
    dismiss_a["dismissedMigrationFingerprints"] = json!([a, a]);
    first
        .save_appearance_preferences(&serde_json::from_value(dismiss_a).unwrap())
        .unwrap();
    let mut dismiss_b = legacy.clone();
    dismiss_b["dismissedMigrationFingerprints"] = json!([b]);
    second
        .save_appearance_preferences(&serde_json::from_value(dismiss_b).unwrap())
        .unwrap();

    legacy["theme"] = json!("system");
    first
        .save_appearance_preferences(&serde_json::from_value(legacy.clone()).unwrap())
        .unwrap();
    let mut state = second.appearance_preferences().unwrap().unwrap();
    assert_eq!(state.sidebar_collapsed, Some(true));
    assert_eq!(state.dismissed_migration_fingerprints, vec![a, b]);
    assert_eq!(serde_json::to_value(&state).unwrap()["theme"], "system");
    state.sidebar_collapsed = Some(false);
    first.save_appearance_preferences(&state).unwrap();
    assert_eq!(
        second.appearance_preferences().unwrap(),
        Some(state.clone())
    );

    let newest = (0..32).map(|n| format!("{n:064x}")).collect::<Vec<_>>();
    let mut rollover = state.clone();
    rollover.dismissed_migration_fingerprints = newest.clone();
    first.save_appearance_preferences(&rollover).unwrap();
    second
        .save_appearance_preferences(&serde_json::from_value(legacy).unwrap())
        .unwrap();
    state = first.appearance_preferences().unwrap().unwrap();
    assert_eq!(state.dismissed_migration_fingerprints, newest);
    for invalid in [vec!["/tmp/path".into()], vec!["c".repeat(64); 33]] {
        let mut bad = state.clone();
        bad.dismissed_migration_fingerprints = invalid;
        assert_eq!(
            second.save_appearance_preferences(&bad).unwrap_err().code,
            "invalid_migration_dismissals"
        );
        assert_eq!(first.appearance_preferences().unwrap(), Some(state.clone()));
    }
}

#[test]
fn rename_selected_conversation_preserves_scope_and_journal_on_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("one", "First project").unwrap();
    store
        .create_session("one", "before", "Original title")
        .unwrap();
    store
        .create_session("one", "other", "Another conversation")
        .unwrap();
    store.create_project("two", "Second project").unwrap();
    store
        .create_session("two", "remote", "Separate conversation")
        .unwrap();
    store.select_session("one", "before").unwrap();
    let journal = store.journal();
    journal.begin_run("before", "run", "Saved prompt").unwrap();
    journal
        .finish("before", "run", "run.cancelled", &json!({}))
        .unwrap();
    let events = journal.replay("before", 0).unwrap();

    for (project, session) in [
        ("one", "other"),
        ("one", "remote"),
        ("two", "before"),
        ("two", "remote"),
    ] {
        assert_eq!(
            store
                .rename_session(project, session, "Wrong scope")
                .unwrap_err()
                .code,
            "session_not_found"
        );
    }
    for name in ["", "Bad\nname", "a".repeat(257).as_str()] {
        assert_eq!(
            store
                .rename_session("one", "before", name)
                .unwrap_err()
                .code,
            "invalid_name"
        );
    }
    let renamed = store
        .rename_session("one", "before", "  Revised title  ")
        .unwrap();
    assert_eq!(renamed.selected_session_id.as_deref(), Some("before"));
    assert_eq!(renamed.sessions[0].name, "Revised title");
    assert_eq!(renamed.sessions[1].name, "Another conversation");
    drop(store);

    let reopened = DesktopStore::open_existing(&path).unwrap();
    assert_eq!(
        reopened.selection().unwrap().sessions[0].name,
        "Revised title"
    );
    assert_eq!(reopened.journal().replay("before", 0).unwrap(), events);
}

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

#[test]
fn provisioning_is_idempotent_and_direct_sessions_survive_profile_removal() {
    use athena_storage::{BotDraft, BotRole};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("first", "One").unwrap();
    store.create_project("second", "Two").unwrap();
    store
        .create_bot(
            "first",
            "data-analyst",
            BotDraft {
                name: "My analyst",
                role: BotRole::Worker,
                instructions: "",
                enabled: false,
            },
        )
        .unwrap();
    store.ensure_default_team("first").unwrap();
    assert!(!store.bot("first", "data-analyst").unwrap().enabled);
    assert_eq!(
        store.bot("first", "data-analyst").unwrap().name,
        "My analyst"
    );
    let first = store
        .open_bot_session("first", "paper-explorer", 1, "direct-a")
        .unwrap();
    assert_eq!(first.selected_session_id.as_deref(), Some("direct-a"));
    assert_eq!(first.sessions[0].bot_id.as_deref(), Some("paper-explorer"));
    let again = store
        .open_bot_session("first", "paper-explorer", 1, "unused")
        .unwrap();
    assert_eq!(again.sessions.len(), 1);
    assert!(store
        .require_session_lead("first", "direct-a", None)
        .is_err());
    assert!(store
        .require_session_lead("first", "direct-a", Some("research-verifier"))
        .is_err());
    store
        .require_session_lead("first", "direct-a", Some("paper-explorer"))
        .unwrap();
    store.retire_bot("first", "paper-explorer", 1).unwrap();
    drop(store);
    let store = DesktopStore::open_existing(&path).unwrap();
    store.ensure_default_team("first").unwrap();
    assert_eq!(store.bots("first").unwrap().len(), 4);
    assert_eq!(store.bot("first", "chief").unwrap().role, BotRole::Overall);
    assert_eq!(
        store.retire_bot("first", "chief", 1).unwrap_err().code,
        "reserved_bot"
    );
    assert!(store
        .open_bot_session("first", "paper-explorer", 2, "unused")
        .is_err());
    store.require_session("first", "direct-a").unwrap();
    store.ensure_default_team("second").unwrap();
    assert_eq!(store.bots("second").unwrap().len(), 5);
    assert!(store.require_session("second", "direct-a").is_err());
}

#[test]
fn project_model_selection_is_bound_to_the_approved_provider_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("private/native.db");
    let db = athena_storage::DesktopStore::open(&path, None).unwrap();
    db.create_project("project", "Project").unwrap();
    db.create_session("project", "session", "Session").unwrap();
    db.select_model("project", "shared-name", true).unwrap();
    assert_eq!(
        db.bound_session_model("project", "session", "ollama-local", true)
            .unwrap(),
        ("shared-name".into(), true)
    );
    assert_eq!(
        db.bound_session_model("project", "session", "hosted", false)
            .unwrap_err()
            .code,
        "model_binding_changed"
    );
    db.select_bound_model("project", "shared-name", false, Some("hosted"))
        .unwrap();
    drop(db);
    let db = athena_storage::DesktopStore::open_existing(&path).unwrap();
    assert_eq!(
        db.bound_session_model("project", "session", "other-origin", false)
            .unwrap_err()
            .code,
        "model_binding_changed"
    );
    assert_eq!(
        db.bound_session_model("project", "session", "ollama-local", true)
            .unwrap_err()
            .code,
        "model_binding_changed"
    );
    assert_eq!(
        db.bound_session_model("project", "session", "hosted", false)
            .unwrap(),
        ("shared-name".into(), false)
    );
}
