use athena_storage::{BotDispatch, BotDraft, BotRole, DesktopStore};

#[test]
fn bot_route_settings_persist_and_change_with_the_profile_revision() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/bots.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("project", "Project").unwrap();
    store
        .create_session("project", "session", "Session")
        .unwrap();
    store.ensure_default_team("project").unwrap();
    let legacy_profile = store.bot("project", "paper-explorer").unwrap();
    assert!(legacy_profile.provider_profile_id.is_none());
    assert!(legacy_profile.reasoning_level.is_none());
    let draft = || BotDraft {
        name: "Worker",
        role: BotRole::Worker,
        instructions: "",
        enabled: true,
    };
    let bot = store
        .create_bot_with_route(
            "project",
            "worker",
            draft(),
            Some(("model", true)),
            (Some("saved-provider"), Some("high")),
        )
        .unwrap();
    store
        .dispatch_bot_revision(
            BotDispatch {
                project: "project",
                session: "session",
                bot: "worker",
                task: "old",
                body: "Work",
                source_run: None,
            },
            Some(bot.revision),
        )
        .unwrap();
    drop(store);

    let store = DesktopStore::open_existing(&path).unwrap();
    let bot = store
        .bots("project")
        .unwrap()
        .into_iter()
        .find(|bot| bot.id == "worker")
        .unwrap();
    assert_eq!(bot.provider_profile_id.as_deref(), Some("saved-provider"));
    assert_eq!(bot.reasoning_level.as_deref(), Some("high"));
    assert_eq!(bot.model.as_deref(), Some("model"));
    let revised = store
        .revise_bot("project", "worker", bot.revision, draft())
        .unwrap();
    assert_eq!(revised.revision, bot.revision + 1);
    assert_eq!(revised.provider_profile_id, bot.provider_profile_id);
    assert_eq!(revised.reasoning_level, bot.reasoning_level);
    assert_eq!(revised.model, bot.model);
    assert_eq!(
        store
            .bot_task("project", "session", "old")
            .err()
            .unwrap()
            .code,
        "bot_revision_changed"
    );
    let cleared = store
        .revise_bot_with_route(
            "project",
            "worker",
            revised.revision,
            draft(),
            None,
            Some((None, None)),
        )
        .unwrap();
    assert!(cleared.provider_profile_id.is_none());
    assert!(cleared.reasoning_level.is_none());
    assert!(cleared.model.is_none());
    assert!(!cleared.model_tools);
}
