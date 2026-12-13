//! DTOs only: neither a server nor a transport is created by these tests.
use std::time::Duration;
use t3_mobile_state::{
    Connection, Environment, MobileState, Origin, Scene, Source, ThreadKey, ThreadView, Visit,
    observed::*,
    timeline::{Reader, Snapshot},
};

const ACTIVE: Marks = Marks {
    archived: Some(false),
    deleted: Some(false),
};
const PROJECT: ProjectRow<'static> = ProjectRow {
    id: "p",
    marks: ACTIVE,
};
const CHAT: ThreadRow<'static> = ThreadRow {
    id: "t",
    project_id: "p",
    marks: ACTIVE,
};

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}
fn direct(name: &str) -> Environment {
    Environment {
        id: name.into(),
        enabled: true,
        cache_read: true,
        source: Source::Direct,
    }
}
fn current<'a>(generation: &'a Generation, environment: &'a Environment) -> Context<'a> {
    Context {
        generation,
        environment,
        project: "p",
        audience: Some(Reader::Observer),
        expires_at: ms(100),
        registered: true,
        connection: Connection::Connected,
        thread_cache_read: true,
        foreground: true,
    }
}
fn open() -> (MobileState, Visit<ThreadKey>) {
    let mut app = MobileState::default();
    assert!(app.try_hide_splash(Duration::ZERO, true, Some(&[])));
    let visit = app.open_thread(ThreadKey::new("a", "t").unwrap(), Origin::Explicit);
    (app, visit)
}

// Independent synthetic records; a real parser must not copy one sequence onto the other.
fn shell(ticket: &Ticket) -> Reply<'_, ShellRows<'_>> {
    Reply {
        ticket,
        sequence: Some(17),
        value: ShellRows {
            schema_version: Some(2),
            projects: &[PROJECT],
            threads: &[CHAT],
        },
    }
}
fn detail(ticket: &Ticket) -> Reply<'_, ThreadRow<'_>> {
    Reply {
        ticket,
        sequence: Some(17),
        value: CHAT,
    }
}

#[test]
fn selected_direct_visit_gets_only_a_read_only_observation_once() {
    let (mut app, visit) = open();
    let env = direct("a");
    let generation = Generation::default();
    let host = current(&generation, &env);
    let mut pair = Pair::default();
    let a = pair.begin(&visit, ms(5), host).unwrap();
    let b = a.clone();
    // Neither the first project nor the first conversation is the selected one.
    let projects = [
        ProjectRow {
            id: "unrelated",
            ..PROJECT
        },
        PROJECT,
    ];
    let threads = [
        ThreadRow {
            id: "other",
            project_id: "unrelated",
            ..CHAT
        },
        CHAT,
    ];
    let mut listing = shell(&a);
    listing.value.projects = &projects;
    listing.value.threads = &threads;
    let audience = pair
        .observe(&mut app, ms(99), host, listing, detail(&b))
        .unwrap();
    assert_eq!(audience, Reader::Observer);
    assert_eq!(app.scene(), Scene::Thread(visit.key(), ThreadView::Chat));
    assert_eq!(
        pair.observe(&mut app, ms(99), host, shell(&a), detail(&b)),
        None
    );
    let reader = app.bind_timeline(&visit, audience).unwrap();
    let blank = || Snapshot {
        key: visit.key(),
        entries: &[],
        runs: &[],
        notices: None,
        suggestions: &[],
    };
    let feed = app.timeline(&reader, blank()).unwrap();
    assert!(feed.read_only && feed.lines.is_empty());
    // A new pair is not a refresh mechanism for a live visit.
    let later = pair.begin(&visit, ms(99), host).unwrap();
    assert_eq!(
        pair.observe(&mut app, ms(99), host, shell(&later), detail(&later)),
        None
    );
    assert!(app.timeline(&reader, blank()).unwrap().read_only);
}

#[test]
fn checked_context_is_required_before_and_after_the_read() {
    let (mut app, visit) = open();
    let env = direct("a");
    let foreign = direct("b");
    let disabled = Environment {
        enabled: false,
        ..env.clone()
    };
    let relay = Environment {
        source: Source::Connect,
        ..env.clone()
    };
    let generation = Generation::default();
    let host = current(&generation, &env);
    let mut pair = Pair::default();
    for denied in [
        Context {
            environment: &foreign,
            ..host
        },
        Context {
            environment: &disabled,
            ..host
        },
        Context {
            environment: &relay,
            ..host
        },
        Context {
            registered: false,
            ..host
        },
        Context {
            connection: Connection::Reconnecting,
            ..host
        },
        Context {
            foreground: false,
            ..host
        },
        Context {
            thread_cache_read: false,
            ..host
        },
        Context {
            audience: None,
            ..host
        },
        Context {
            audience: Some(Reader::Guest),
            ..host
        },
        Context {
            audience: Some(Reader::Operator),
            ..host
        },
        Context {
            expires_at: ms(5),
            ..host
        },
        Context {
            project: "",
            ..host
        },
    ] {
        assert!(pair.begin(&visit, ms(5), denied).is_none());
        let t = pair.begin(&visit, ms(5), host).unwrap();
        assert_eq!(
            pair.observe(&mut app, ms(10), denied, shell(&t), detail(&t)),
            None
        );
        assert_eq!(
            pair.observe(&mut app, ms(11), host, shell(&t), detail(&t)),
            None
        );
    }
    let changed = Generation::default();
    for (time, context) in [
        (4, host),
        (100, host),
        (101, host),
        (
            10,
            Context {
                generation: &changed,
                ..host
            },
        ),
        (
            10,
            Context {
                expires_at: ms(120),
                ..host
            },
        ),
        (
            10,
            Context {
                project: "q",
                ..host
            },
        ),
    ] {
        let t = pair.begin(&visit, ms(5), host).unwrap();
        assert_eq!(
            pair.observe(&mut app, ms(time), context, shell(&t), detail(&t)),
            None
        );
    }
    assert_eq!(app.scene(), Scene::Thread(visit.key(), ThreadView::Opening));
}

#[test]
fn equal_ids_cannot_replace_the_host_pair_or_current_visit() {
    let (mut app, visit) = open();
    let env = direct("a");
    let generation = Generation::default();
    let host = current(&generation, &env);
    let mut pair = Pair::default();
    let cancelled = pair.begin(&visit, ms(5), host).unwrap();
    pair.cancel();
    assert_eq!(
        pair.observe(
            &mut app,
            ms(10),
            host,
            shell(&cancelled),
            detail(&cancelled)
        ),
        None
    );
    let stale = pair.begin(&visit, ms(10), host).unwrap();
    app.home();
    let next = app.open_thread(visit.key().clone(), Origin::Explicit);
    assert_eq!(
        pair.observe(&mut app, ms(11), host, shell(&stale), detail(&stale)),
        None
    );
    let mut other = Pair::default();
    let foreign = direct("b");
    let second = app.open_thread(ThreadKey::new("b", "t").unwrap(), Origin::Explicit);
    let other_generation = Generation::default();
    let other_ticket = other
        .begin(&second, ms(12), current(&other_generation, &foreign))
        .unwrap();
    app.home();
    let reopened = app.open_thread(next.key().clone(), Origin::Explicit);
    let old = pair.begin(&reopened, ms(13), host).unwrap();
    let latest = pair.begin(&reopened, ms(14), host).unwrap();
    for early in [&old, &other_ticket] {
        for (s, t) in [(early, early), (early, &latest), (&latest, early)] {
            assert_eq!(
                pair.observe(&mut app, ms(15), host, shell(s), detail(t)),
                None
            );
        }
    }
    assert_eq!(
        app.scene(),
        Scene::Thread(reopened.key(), ThreadView::Opening)
    );
    assert_eq!(
        pair.observe(&mut app, ms(16), host, shell(&latest), detail(&latest)),
        Some(Reader::Observer)
    );
}

#[test]
fn missing_revisions_hidden_or_ambiguous_rows_never_imply_deletion() {
    let (mut app, visit) = open();
    let env = direct("a");
    let generation = Generation::default();
    let host = current(&generation, &env);
    let mut pair = Pair::default();
    let mut verify = |projects: &[ProjectRow<'_>],
                      threads: &[ThreadRow<'_>],
                      chosen: ThreadRow<'_>,
                      schema: Option<u8>,
                      list_seq: Option<i64>,
                      read_seq: Option<i64>| {
        let t = pair.begin(&visit, ms(1), host).unwrap();
        let list = Reply {
            ticket: &t,
            sequence: list_seq,
            value: ShellRows {
                projects,
                threads,
                schema_version: schema,
            },
        };
        let read = Reply {
            ticket: &t,
            sequence: read_seq,
            value: chosen,
        };
        assert_eq!(pair.observe(&mut app, ms(2), host, list, read), None);
        // A rejected pair cannot be "repaired" later with the original ticket.
        assert_eq!(
            pair.observe(&mut app, ms(3), host, shell(&t), detail(&t)),
            None
        );
        assert_eq!(app.scene(), Scene::Thread(visit.key(), ThreadView::Opening));
    };
    for (schema, list, read) in [
        (None, Some(17), Some(17)),
        (Some(1), Some(17), Some(17)),
        (Some(2), None, None),
        (Some(2), None, Some(17)),
        (Some(2), Some(17), None),
        (Some(2), Some(-1), Some(-1)),
        (Some(2), Some(17), Some(16)),
        (Some(2), Some(17), Some(18)),
    ] {
        verify(&[PROJECT], &[CHAT], CHAT, schema, list, read);
    }
    let mut check = |p: &[ProjectRow<'_>], rows: &[ThreadRow<'_>], selected: ThreadRow<'_>| {
        verify(p, rows, selected, Some(2), Some(17), Some(17))
    };
    check(&[], &[CHAT], CHAT);
    check(&[PROJECT], &[], CHAT);
    check(&[PROJECT, PROJECT], &[CHAT], CHAT);
    check(&[PROJECT], &[CHAT, CHAT], CHAT);
    check(&[ProjectRow { id: "q", ..PROJECT }], &[CHAT], CHAT);
    for wrong in [
        ThreadRow { id: "t-2", ..CHAT },
        ThreadRow {
            project_id: "q",
            ..CHAT
        },
    ] {
        check(&[PROJECT], &[wrong], CHAT);
        check(&[PROJECT], &[CHAT], wrong);
        check(&[PROJECT], &[wrong], wrong);
    }
    for marks in [
        Marks::default(),
        Marks {
            archived: None,
            ..ACTIVE
        },
        Marks {
            deleted: None,
            ..ACTIVE
        },
        Marks {
            archived: Some(true),
            ..ACTIVE
        },
        Marks {
            deleted: Some(true),
            ..ACTIVE
        },
    ] {
        let invalid = ThreadRow { marks, ..CHAT };
        check(&[ProjectRow { marks, ..PROJECT }], &[CHAT], CHAT);
        check(&[PROJECT], &[invalid], CHAT);
        check(&[PROJECT], &[CHAT], invalid);
        check(&[PROJECT], &[CHAT, invalid], CHAT);
    }
}
