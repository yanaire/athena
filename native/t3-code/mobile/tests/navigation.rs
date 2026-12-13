use ThreadView::*;
use std::time::Duration;
use t3_mobile_state::*;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn env(id: &str, source: Source) -> Environment {
    Environment {
        id: id.into(),
        source,
        enabled: true,
        cache_read: true,
    }
}

fn key(id: &str) -> ThreadKey {
    ThreadKey::new(id, "same-thread").unwrap()
}

fn started() -> MobileState {
    let mut app = MobileState::default();
    assert!(app.try_hide_splash(ms(0), true, Some(&[])));
    app
}

fn frame<'a>(visit: &'a Visit<ThreadKey>, env: &'a Environment) -> Frame<'a> {
    Frame {
        key: visit.key(),
        environment: Some(env),
        selected: None,
        listed: false,
        removed_by_shell: false,
        focused: true,
        has_inspector: false,
        read: Readiness {
            loading_connections: false,
            registered: true,
            cache_read: true,
            connection: Connection::Connected,
            shell: Shell::Live,
            shell_error: false,
            detail: Detail::Live,
            detail_error: None,
        },
    }
}

fn show(
    app: &mut MobileState,
    visit: &Visit<ThreadKey>,
    now: u64,
    frame: &Frame<'_>,
    want: ThreadView,
) {
    assert!(app.observe(visit, ms(now), frame));
    assert_eq!(app.scene(), Scene::Thread(visit.key(), want));
}

#[test]
fn launch_gate_checks_all_enabled_caches_and_every_pending_layout() {
    let mut app = MobileState::default();
    assert_eq!(app.scene(), Scene::Splash);
    let mut saved = [
        env("a", Source::Direct),
        env("b", Source::Connect),
        env("c", Source::Connect),
    ];
    saved[1].cache_read = false;
    saved[2].cache_read = false;
    saved[2].enabled = false;
    assert!(!app.try_hide_splash(ms(10), true, None));
    assert!(!app.try_hide_splash(ms(11), true, Some(&saved)));
    let a = app.hold_home_rows().unwrap();
    let b = app.hold_home_rows().unwrap();
    saved[1].cache_read = true;
    drop(a);
    assert!(!app.try_hide_splash(ms(12), true, Some(&saved)));
    drop(b);
    assert!(app.try_hide_splash(ms(13), true, Some(&saved)));
    assert_eq!(app.scene(), Scene::Home);
    assert!(app.hold_home_rows().is_none());
    assert!(!app.try_hide_splash(ms(14), true, Some(&saved)));
}

#[test]
fn splash_timeout_never_skips_preferences() {
    for preferences in [false, true] {
        for ready in [false, true] {
            for held in [false, true] {
                for time in [1499, 1500] {
                    let mut app = MobileState::default();
                    let _rows = held.then(|| app.hold_home_rows().unwrap());
                    let hidden = app.try_hide_splash(ms(time), preferences, ready.then_some(&[]));
                    assert_eq!(hidden, preferences && (time == 1500 || (ready && !held)));
                }
            }
        }
    }
}

#[test]
fn initial_non_home_navigation_settles_rows_not_the_cache_or_preferences() {
    let mut app = MobileState::default();
    let _list = app.hold_home_rows().unwrap();
    app.connections();
    assert!(app.hold_home_rows().is_none());
    assert!(!app.try_hide_splash(ms(10), true, None));
    assert!(!app.try_hide_splash(ms(11), false, Some(&[])));
    assert!(app.try_hide_splash(ms(12), true, Some(&[])));
    assert_eq!(app.scene(), Scene::Connections);
    app.home();
    assert_eq!(app.scene(), Scene::Home);
}

#[test]
fn direct_ids_do_not_suppress_connect_offers_but_disabled_saved_relays_do() {
    let mut saved = [
        env("disabled", Source::Connect),
        env("same", Source::Direct),
        env("online", Source::Connect),
        env("other", Source::Direct),
    ];
    saved[0].enabled = false;
    let offered = ["same", "disabled", "extra", "online"].map(String::from);
    let rows = sections(&saved, Some(&offered));
    assert_eq!(rows.direct, [&saved[1], &saved[3]]);
    assert_eq!(rows.connect, [&saved[0], &saved[2]]);
    assert_eq!(rows.available_connect, ["same", "extra"]);
    assert!(sections(&saved, None).available_connect.is_empty());
}

#[test]
fn draft_completion_is_in_place_once_and_only_on_the_originating_visit() {
    let mut app = started();
    let first = DraftKey {
        request: Some("request".into()),
        environment: Some("west".into()),
        project: Some("p".into()),
        ..Default::default()
    };
    assert_ne!(
        first,
        DraftKey {
            request: Some("other".into()),
            ..first.clone()
        }
    );
    assert_ne!(
        first,
        DraftKey {
            incoming_share: Some("share".into()),
            ..first.clone()
        }
    );
    let stale = app.draft(first.clone());
    let current = app.draft(first.clone());
    assert!(app.submitted(&stale, key("west")).is_none());
    assert!(app.submitted(&current, key("east")).is_none());
    assert_eq!(app.scene(), Scene::Draft(&first));
    let chat = app.submitted(&current, key("west")).unwrap();
    assert_eq!(app.scene(), Scene::Thread(chat.key(), Opening));
    assert!(app.submitted(&current, key("west")).is_none());
}

#[test]
fn stale_environment_selection_and_a_b_a_responses_do_not_replace_the_current_thread() {
    assert!(ThreadKey::new("", "thread").is_none());
    assert!(ThreadKey::new("a", "").is_none());
    assert_ne!(ThreadKey::new("a:b", "c"), ThreadKey::new("a", "b:c"));
    let mut app = started();
    let west = env("west", Source::Direct);
    let east = env("east", Source::Connect);
    let old = app.open_thread(key("west"), Origin::Explicit);
    let away = app.open_thread(key("east"), Origin::Explicit);
    let now = app.open_thread(key("west"), Origin::Explicit);
    let mut fresh = frame(&now, &west);
    fresh.selected = Some(Selection {
        key: now.key(),
        archived_or_deleted: false,
    });
    assert!(!app.observe(&old, ms(1), &fresh));
    assert!(!app.observe(&away, ms(1), &frame(&away, &east)));
    assert!(!app.observe(
        &now,
        ms(1),
        &Frame {
            key: away.key(),
            ..fresh
        }
    ));
    assert!(!app.observe(
        &now,
        ms(1),
        &Frame {
            environment: Some(&east),
            ..fresh
        }
    ));
    assert!(!app.observe(
        &now,
        ms(1),
        &Frame {
            selected: Some(Selection {
                key: away.key(),
                archived_or_deleted: false
            }),
            ..fresh
        }
    ));
    assert_eq!(app.scene(), Scene::Thread(now.key(), Opening));
    show(&mut app, &now, 10, &fresh, Chat);
    assert!(!app.observe(&now, ms(9), &frame(&now, &west)));
    assert_eq!(app.scene(), Scene::Thread(now.key(), Chat));
    app.connections();
    assert!(!app.observe(&now, ms(11), &fresh));
}

#[test]
fn reconnect_retries_keep_the_wait_view_and_a_cached_row_immediately_wins() {
    let mut app = started();
    let saved = env("lab", Source::Direct);
    let visit = app.open_thread(key("lab"), Origin::Explicit);
    let mut f = frame(&visit, &saved);
    f.read.connection = Connection::Offline;
    f.read.cache_read = false;
    show(&mut app, &visit, 100, &f, Opening);
    assert_eq!(app.thread_deadline(), Some(ms(1100)));
    show(&mut app, &visit, 1099, &f, Opening);
    show(
        &mut app,
        &visit,
        1100,
        &f,
        ConnectionWait { retrying: false },
    );
    f.read.connection = Connection::Connecting;
    show(
        &mut app,
        &visit,
        1120,
        &f,
        ConnectionWait { retrying: true },
    );
    f.selected = Some(Selection {
        key: f.key,
        archived_or_deleted: false,
    });
    f.read.detail = Detail::Cached;
    show(&mut app, &visit, 1130, &f, Chat);
    assert_eq!(app.thread_deadline(), Some(ms(1500)));
    f.read.connection = Connection::Reconnecting;
    f.selected = None;
    show(
        &mut app,
        &visit,
        1499,
        &f,
        ConnectionWait { retrying: false },
    );
    f.selected = Some(Selection {
        key: f.key,
        archived_or_deleted: false,
    });
    show(&mut app, &visit, 1500, &f, Chat);
    f.selected = None;
    show(&mut app, &visit, 1501, &f, Opening);
    assert_eq!(app.thread_deadline(), Some(ms(2501)));
}

#[test]
fn quick_recovery_cancels_the_deadline_and_the_old_error_is_not_a_new_failure() {
    let mut app = started();
    let saved = env("lab", Source::Connect);
    let visit = app.open_thread(key("lab"), Origin::Explicit);
    let mut f = frame(&visit, &saved);
    f.read.detail = Detail::Empty;
    f.read.connection = Connection::Error;
    f.read.detail_error = Some(8);
    show(&mut app, &visit, 100, &f, Opening);
    f.read.connection = Connection::Connected;
    show(&mut app, &visit, 300, &f, Opening);
    assert_eq!(app.thread_deadline(), None);
    f.read.detail_error = Some(9);
    show(
        &mut app,
        &visit,
        320,
        &f,
        ThreadView::Unavailable(t3_mobile_state::Unavailable::Missing),
    );
}

#[test]
fn loading_and_unavailable_reasons_are_distinct_even_without_a_saved_connection() {
    use t3_mobile_state::Unavailable as Why;
    let mut app = started();
    let mut saved = env("lab", Source::Direct);
    saved.enabled = false;
    let visit = app.open_thread(key("lab"), Origin::Explicit);
    let mut f = frame(&visit, &saved);
    f.read.registered = false;
    f.read.connection = Connection::Unsupported;
    f.read.loading_connections = true;
    show(&mut app, &visit, 0, &f, Opening);
    f.read.loading_connections = false;
    show(
        &mut app,
        &visit,
        1,
        &f,
        ThreadView::Unavailable(Why::UnknownEnvironment),
    );
    f.read.registered = true;
    f.read.cache_read = false;
    show(&mut app, &visit, 2, &f, Opening);
    f.read.cache_read = true;
    show(
        &mut app,
        &visit,
        3,
        &f,
        ThreadView::Unavailable(Why::SwitchedOff),
    );
    f.environment = None;
    show(
        &mut app,
        &visit,
        4,
        &f,
        ThreadView::Unavailable(Why::Unsupported),
    );
    f.read.connection = Connection::Connected;
    f.read.shell = Shell::Synchronizing;
    show(&mut app, &visit, 5, &f, Opening);
    f.read.shell_error = true;
    show(
        &mut app,
        &visit,
        6,
        &f,
        ThreadView::Unavailable(Why::Missing),
    );
}

#[test]
fn deleted_detail_redirects_only_a_focused_previously_shown_visit() {
    let mut app = started();
    let saved = env("lab", Source::Connect);
    let visit = app.open_thread(key("lab"), Origin::Explicit);
    let mut f = frame(&visit, &saved);
    f.read.detail = Detail::Deleted;
    show(
        &mut app,
        &visit,
        1,
        &f,
        ThreadView::Unavailable(t3_mobile_state::Unavailable::Missing),
    );
    f.selected = Some(Selection {
        key: f.key,
        archived_or_deleted: false,
    });
    show(&mut app, &visit, 2, &f, Chat);
    f.selected = None;
    f.focused = false;
    show(&mut app, &visit, 3, &f, Opening);
    f.focused = true;
    show(&mut app, &visit, 4, &f, ReplaceWithDraft);
    let again = app.open_thread(key("lab"), Origin::Explicit);
    show(
        &mut app,
        &again,
        5,
        &f,
        ThreadView::Unavailable(t3_mobile_state::Unavailable::Missing),
    );
}

#[test]
fn reopened_archive_waits_for_sync_unless_removed_or_no_sync_is_expected() {
    let mut app = started();
    let saved = env("lab", Source::Connect);
    let visit = app.open_thread(key("lab"), Origin::WorkspaceRestore);
    let mut f = frame(&visit, &saved);
    f.selected = Some(Selection {
        key: f.key,
        archived_or_deleted: true,
    });
    f.read.detail = Detail::Cached;
    f.read.shell = Shell::Cached;
    f.listed = true;
    show(&mut app, &visit, 1, &f, Opening);
    f.read.connection = Connection::Offline;
    show(&mut app, &visit, 2, &f, CloseReopened);
    f.read.connection = Connection::Connecting;
    f.removed_by_shell = true;
    f.has_inspector = true;
    show(&mut app, &visit, 3, &f, Chat);
    f.has_inspector = false;
    show(&mut app, &visit, 4, &f, CloseReopened);
    f.removed_by_shell = false;
    f.read.detail = Detail::Live;
    show(&mut app, &visit, 5, &f, CloseReopened);
}

#[test]
fn only_a_listed_live_shell_proves_an_auto_restored_route() {
    let mut app = started();
    let saved = env("lab", Source::Connect);
    let visit = app.open_thread(key("lab"), Origin::WorkspaceRestore);
    let mut f = frame(&visit, &saved);
    f.listed = true;
    f.selected = Some(Selection {
        key: f.key,
        archived_or_deleted: false,
    });
    show(&mut app, &visit, 1, &f, Chat);
    f.listed = false;
    f.selected = None;
    f.removed_by_shell = true;
    f.read.detail = Detail::Deleted;
    show(&mut app, &visit, 2, &f, ReplaceWithDraft);
}
