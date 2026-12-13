//! Exercise the production host on one Context, including RawInput and the output
//! paint primitives. No transport, keyboard service or OS window is constructed.
use egui::{
    Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, SafeAreaInsets, Shape,
    epaint::MarginF32, pos2, vec2,
};
use std::{collections::HashMap, time::Duration};
use t3_mobile_state::{
    Connection, Detail, Environment, Frame, MobileState, Readiness, Scene, Selection, Shell,
    Source, ThreadKey, ThreadView, home, timeline::*,
};
use t3_mobile_view::{
    Commands, Empty, Home, Labels,
    host::{Action, Host, Output, Page, Rejected, Ticket},
};

fn host() -> Host {
    let mut app = MobileState::default();
    assert!(app.try_hide_splash(Duration::ZERO, true, Some(&[])));
    Host::at_home(app).unwrap()
}
fn env(id: &str) -> Environment {
    Environment {
        id: id.into(),
        source: Source::Direct,
        enabled: true,
        cache_read: true,
    }
}
fn key(id: &str) -> ThreadKey {
    ThreadKey::new(id, "not-for-display-id").unwrap()
}
fn live<'a>(key: &'a ThreadKey, environment: &'a Environment) -> Frame<'a> {
    Frame {
        key,
        environment: Some(environment),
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
        selected: Some(Selection {
            key,
            archived_or_deleted: false,
        }),
        listed: true,
        removed_by_shell: false,
        focused: true,
        has_inspector: false,
    }
}
fn raw() -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390., 844.))),
        ..Default::default()
    }
}
fn pointer(pos: Pos2, pressed: bool) -> RawInput {
    RawInput {
        events: vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ],
        ..raw()
    }
}
fn press(key: Key) -> RawInput {
    RawInput {
        events: [true, false]
            .map(|pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .to_vec(),
        ..raw()
    }
}
fn texts(output: &FullOutput) -> impl Iterator<Item = (&str, Rect)> {
    assert!(output.platform_output.commands.is_empty());
    output.shapes.iter().filter_map(|node| match &node.shape {
        Shape::Text(t) => Some((t.galley.text(), t.galley.rect.translate(t.pos.to_vec2()))),
        _ => None,
    })
}
fn find(output: &FullOutput, label: &str) -> Rect {
    texts(output)
        .find(|(text, _)| *text == label)
        .unwrap_or_else(|| panic!("Missing {label}: {:?}", texts(output).collect::<Vec<_>>()))
        .1
}
fn rejected(output: Output, error: Rejected) {
    assert_eq!(output.action, Err(error));
    assert_eq!(texts(&output.frame).count(), 0);
}

fn list(host: &mut Host, token: &Ticket, input: RawInput) -> Output {
    let rows = ["Desk", "Notebook"].map(|title| home::HomeThread {
        key: key(title),
        title: title.to_owned(),
        project: "project-hidden".to_owned(),
        lineage: home::Lineage::Listed,
        archived: false,
        continues_as: None,
        activity: Default::default(),
        placement: Default::default(),
    });
    let environments = ["Desk", "Notebook"].map(env);
    let snapshots = [0, 1].map(|i| home::Snapshot {
        environment: &environments[i],
        connection: Connection::Connected,
        shell: Shell::Live,
        supports_settlement: true,
        supports_snooze: true,
        threads: std::slice::from_ref(&rows[i]),
    });
    let filter = home::Filter::default();
    let layout = home::project(&snapshots, filter, 0, str::cmp).unwrap();
    let labels = HashMap::<ThreadKey, Labels>::new();
    host.run(
        token,
        input,
        Page::Home(&Home {
            scope: 0,
            layout: &layout,
            filter,
            labels: &labels,
            commands: Commands::default(),
            empty: Empty::NoThreads,
            text_scale: 1.,
        }),
        1.,
    )
}
fn open(host: &mut Host, name: &str) -> Ticket {
    let token = host.ticket();
    for _ in 0..2 {
        assert_eq!(list(host, &token, raw()).action, Ok(None));
    }
    let out = list(host, &token, raw()).frame;
    let position = find(&out, name).center();
    assert_eq!(list(host, &token, pointer(position, true)).action, Ok(None));
    assert_eq!(
        list(host, &token, pointer(position, false)).action,
        Ok(Some(Action::Opened(key(name))))
    );
    assert_eq!(host.scene(), Scene::Thread(&key(name), ThreadView::Opening));
    host.ticket()
}
fn read(host: &mut Host, ticket: &Ticket, key: &ThreadKey, input: RawInput) -> Output {
    let entries = [Scoped {
        key,
        value: Entry::Message(Message {
            id: "private-message-id",
            content: Body::Text("Current reply"),
            sender: Sender::Assistant {
                streaming: false,
                cancelled: false,
            },
            attachments: false,
        }),
    }];
    let snapshot = Snapshot {
        key,
        entries: &entries,
        runs: &[],
        notices: None,
        suggestions: &[],
    };
    host.run(
        ticket,
        input,
        Page::Thread {
            title: "Current title",
            subtitle: key.environment(),
            snapshot: &snapshot,
            local: None,
        },
        1.,
    )
}
fn observe(host: &mut Host, ticket: &Ticket, row: &Frame<'_>, reader: Reader) -> Ticket {
    assert!(host.observe(ticket, Duration::ZERO, row, reader));
    host.ticket()
}
fn thread(host: &mut Host) -> Ticket {
    let token = open(host, "Notebook");
    observe(
        host,
        &token,
        &live(&key("Notebook"), &env("Notebook")),
        Reader::Operator,
    )
}
const BACK: Pos2 = pos2(28., 28.);

#[test]
fn one_egui_context_opens_the_tapped_environment_and_returns_to_the_list() {
    assert!(Host::at_home(MobileState::default()).is_none());
    let mut h = host();
    let list_token = h.ticket();
    let opening = open(&mut h, "Notebook");
    rejected(list(&mut h, &list_token, raw()), Rejected::Stale);
    let out = h.run(&opening, raw(), Page::Pending, 1.);
    assert!(find(&out.frame, "T3 Code").bottom() < find(&out.frame, "Opening thread…").top());
    let (k, e) = (key("Notebook"), env("Notebook"));
    let now = observe(&mut h, &opening, &live(&k, &e), Reader::Operator);
    rejected(read(&mut h, &opening, &k, raw()), Rejected::Stale);
    for _ in 0..3 {
        let out = read(&mut h, &now, &k, raw());
        find(&out.frame, "Current title");
        find(&out.frame, "Notebook");
        find(&out.frame, "Current reply");
        assert!(
            !texts(&out.frame)
                .any(|(s, _)| s.contains("private-") || s.contains("not-for-display"))
        );
        assert!(
            !h.context()
                .tessellate(out.frame.shapes, out.frame.pixels_per_point)
                .is_empty()
        );
    }
    assert_eq!(read(&mut h, &now, &k, pointer(BACK, true)).action, Ok(None));
    assert_eq!(
        read(&mut h, &now, &k, pointer(BACK, false)).action,
        Ok(Some(Action::Returned))
    );
    assert_eq!(h.scene(), Scene::Home);
    let desk = open(&mut h, "Desk");
    assert!(!h.observe(&now, Duration::ZERO, &live(&k, &e), Reader::Operator));
    assert!(!h.observe(&desk, Duration::ZERO, &live(&k, &e), Reader::Operator));
    assert!(!h.back(&now));
    let now = observe(
        &mut h,
        &desk,
        &live(&key("Desk"), &env("Desk")),
        Reader::Observer,
    );
    rejected(
        read(&mut h, &now, &k, raw()),
        Rejected::Feed(FeedError::WrongThread),
    );
    let out = read(&mut h, &now, &key("Desk"), raw());
    find(&out.frame, "Desk");
    assert!(texts(&out.frame).all(|(s, _)| s != "Notebook"));
}

#[test]
fn updates_keep_binding_but_reopening_the_same_thread_cannot_retarget_a_callback() {
    let mut h = host();
    let first = thread(&mut h);
    let (k, e) = (key("Notebook"), env("Notebook"));
    let row = live(&k, &e);
    assert!(h.observe(&first, Duration::from_secs(2), &row, Reader::Operator));
    assert!(!h.observe(&first, Duration::from_secs(1), &row, Reader::Operator));
    find(&read(&mut h, &first, &k, raw()).frame, "Current reply");
    assert!(h.back(&first));
    let second = thread(&mut h);
    assert!(!h.observe(&first, Duration::from_secs(5), &row, Reader::Operator));
    assert!(!h.back(&first));
    rejected(read(&mut h, &first, &k, raw()), Rejected::Stale);
    rejected(read(&mut host(), &second, &k, raw()), Rejected::Stale);
    find(&read(&mut h, &second, &k, raw()).frame, "Current reply");
}

#[test]
fn authorization_changes_and_reconnect_drop_stale_content_and_in_flight_pressure() {
    let mut h = host();
    let token = thread(&mut h);
    let (k, e) = (key("Notebook"), env("Notebook"));
    let mut row = live(&k, &e);
    for _ in 0..2 {
        find(&read(&mut h, &token, &k, raw()).frame, "Current reply");
    }
    assert_eq!(
        read(&mut h, &token, &k, pointer(BACK, true)).action,
        Ok(None)
    );
    let observer = observe(&mut h, &token, &row, Reader::Observer);
    rejected(read(&mut h, &token, &k, raw()), Rejected::Stale);
    assert_eq!(
        read(&mut h, &observer, &k, pointer(BACK, false)).action,
        Ok(None)
    );
    let guest = observe(&mut h, &observer, &row, Reader::Guest);
    rejected(read(&mut h, &guest, &k, raw()), Rejected::Hidden);
    find(
        &h.run(&guest, raw(), Page::Pending, 1.).frame,
        "Thread unavailable",
    );
    let owner = observe(&mut h, &guest, &row, Reader::Operator);
    rejected(read(&mut h, &token, &k, raw()), Rejected::Stale);
    find(&read(&mut h, &owner, &k, raw()).frame, "Current title");
    row.read.connection = Connection::Reconnecting;
    row.read.detail = Detail::Cached;
    let cached = observe(&mut h, &owner, &row, Reader::Operator);
    rejected(read(&mut h, &owner, &k, raw()), Rejected::Stale);
    find(&read(&mut h, &cached, &k, raw()).frame, "Current reply");
    h.invalidate();
    rejected(read(&mut h, &cached, &k, raw()), Rejected::Stale);
    let next = h.ticket();
    rejected(read(&mut h, &next, &k, raw()), Rejected::Hidden);
}

#[test]
fn inspector_and_focus_loss_blank_the_frame_until_an_authorized_return() {
    let mut h = host();
    let current = thread(&mut h);
    let (k, e) = (key("Notebook"), env("Notebook"));
    let mut frame = live(&k, &e);
    frame.has_inspector = true;
    let covered = observe(&mut h, &current, &frame, Reader::Operator);
    rejected(read(&mut h, &covered, &k, raw()), Rejected::Hidden);
    assert!(!h.back(&covered));
    frame.has_inspector = false;
    let active = observe(&mut h, &covered, &frame, Reader::Operator);
    find(&read(&mut h, &active, &k, raw()).frame, "Current reply");
    let mut blur = pointer(BACK, true);
    blur.events.push(Event::WindowFocused(false));
    rejected(read(&mut h, &active, &k, blur), Rejected::Hidden);
    let token = h.ticket();
    assert!(!h.observe(&token, Duration::ZERO, &frame, Reader::Operator));
    assert!(!h.back(&token));
    rejected(read(&mut h, &active, &k, raw()), Rejected::Stale);
    rejected(
        read(&mut h, &token, &k, pointer(BACK, false)),
        Rejected::Hidden,
    );
    let fresh = observe(&mut h, &token, &frame, Reader::Observer);
    find(&read(&mut h, &fresh, &k, raw()).frame, "Current reply");
}

#[test]
fn missing_unsupported_or_removed_detail_never_reuses_the_previous_title() {
    let mut h = host();
    let mut token = thread(&mut h);
    let (k, e) = (key("Notebook"), env("Notebook"));
    let mut frame = live(&k, &e);
    for case in 0..7 {
        match case {
            0 => frame.read.registered = false,
            1 => frame.environment = None,
            2 => frame.read.connection = Connection::Unsupported,
            3 => frame.read.detail = Detail::Deleted,
            4 => frame.removed_by_shell = true,
            5 => frame.selected.as_mut().unwrap().archived_or_deleted = true,
            _ => frame.read.detail = Detail::Empty,
        }
        token = observe(&mut h, &token, &frame, Reader::Operator);
        rejected(read(&mut h, &token, &k, raw()), Rejected::Hidden);
        frame = live(&k, &e);
        token = observe(&mut h, &token, &frame, Reader::Operator);
        find(&read(&mut h, &token, &k, raw()).frame, "Current reply");
    }
}

#[test]
fn grace_deadline_and_unavailable_view_keep_back_keyboard_and_safe_area() {
    let mut h = host();
    let mut token = open(&mut h, "Notebook");
    let (k, e) = (key("Notebook"), env("Notebook"));
    let mut frame = live(&k, &e);
    frame.read.connection = Connection::Offline;
    frame.selected = None;
    frame.listed = false;
    frame.read.detail = Detail::Empty;
    token = observe(&mut h, &token, &frame, Reader::Operator);
    let deadline = h.thread_deadline().unwrap();
    assert_eq!(deadline, Duration::from_secs(1));
    find(
        &h.run(&token, raw(), Page::Pending, 1.).frame,
        "Opening thread…",
    );
    assert!(h.observe(&token, deadline, &frame, Reader::Operator));
    token = h.ticket();
    let mut input = raw();
    input.safe_area_insets = Some(SafeAreaInsets(MarginF32 {
        top: 35.,
        bottom: 20.,
        left: 9.,
        right: 9.,
    }));
    input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 568.)));
    let out = h.run(&token, input.clone(), Page::Pending, 1.3);
    let waiting = find(&out.frame, "Can't reach environment");
    assert!(waiting.top() >= 35. && waiting.bottom() <= 548.);
    assert!(waiting.left() >= 9. && waiting.right() <= 311.);
    assert!(find(&out.frame, "Thread").top() >= 35.);
    frame.read.connection = Connection::Unsupported;
    assert!(h.observe(&token, deadline, &frame, Reader::Operator));
    token = h.ticket();
    for _ in 0..3 {
        find(
            &h.run(&token, input.clone(), Page::Pending, 1.3).frame,
            "Client not supported",
        );
    }
    assert_eq!(
        h.run(&token, press(Key::Tab), Page::Pending, 1.3).action,
        Ok(None)
    );
    assert_eq!(
        h.run(&token, press(Key::Enter), Page::Pending, 1.3).action,
        Ok(Some(Action::Returned))
    );
    assert_eq!(h.scene(), Scene::Home);
}

#[test]
fn load_earlier_is_only_an_intent_scoped_to_the_visible_binding() {
    use t3_mobile_state::history::{Button, Head};
    let mut h = host();
    let ticket = thread(&mut h);
    let k = key("Notebook");
    h.history(&ticket)
        .unwrap()
        .replace(Head {
            key: &k,
            more: true,
            cursor: Some("private-cursor"),
            failed: false,
        })
        .unwrap();
    for _ in 0..3 {
        let out = read(&mut h, &ticket, &k, raw());
        assert_eq!(out.action, Ok(None));
        assert!(!texts(&out.frame).any(|(s, _)| s.contains("private-cursor")));
    }
    let target = find(
        &read(&mut h, &ticket, &k, raw()).frame,
        "Load earlier activity",
    )
    .center();
    assert_eq!(
        read(&mut h, &ticket, &k, pointer(target, true)).action,
        Ok(None)
    );
    assert_eq!(
        read(&mut h, &ticket, &k, pointer(target, false)).action,
        Ok(Some(Action::LoadEarlier))
    );
    let mut earlier = h.history(&ticket).unwrap();
    assert_eq!(earlier.control().button, Some(Button::Ready));
    let request = earlier.begin().unwrap();
    assert_eq!(request.cursor(), "private-cursor");
    find(
        &read(&mut h, &ticket, &k, raw()).frame,
        "Loading earlier activity…",
    );
    let token = observe(
        &mut h,
        &ticket,
        &live(&k, &env("Notebook")),
        Reader::Observer,
    );
    assert!(h.history(&ticket).is_none());
    let mut fresh = h.history(&token).unwrap();
    assert_eq!(fresh.control().button, None);
    assert!(fresh.failed(&request).is_err());
}

#[test]
fn list_switch_discards_old_release_and_no_frame_auto_opens_a_thread() {
    let mut h = host();
    let initial = h.ticket();
    let out = list(&mut h, &initial, raw());
    let target = find(&out.frame, "Desk").center();
    assert_eq!(
        list(&mut h, &initial, pointer(target, true)).action,
        Ok(None)
    );
    h.invalidate();
    let fresh = h.ticket();
    rejected(
        list(&mut h, &initial, pointer(target, false)),
        Rejected::Stale,
    );
    assert_eq!(
        list(&mut h, &fresh, pointer(target, false)).action,
        Ok(None)
    );
    assert_eq!(h.scene(), Scene::Home);
    rejected(h.run(&fresh, raw(), Page::Pending, 1.), Rejected::WrongPage);
    let opening = open(&mut h, "Desk");
    rejected(list(&mut h, &opening, raw()), Rejected::WrongPage);
    let env = env("Desk");
    let key = key("Desk");
    let mut mounted = live(&key, &env);
    mounted.focused = false;
    let hidden = observe(&mut h, &opening, &mounted, Reader::Operator);
    rejected(h.run(&hidden, raw(), Page::Pending, 1.), Rejected::Hidden);
    assert!(!h.back(&hidden));
    mounted.focused = true;
    let focused = observe(&mut h, &hidden, &mounted, Reader::Operator);
    assert!(h.back(&focused));
    assert_eq!(h.scene(), Scene::Home);
}

#[path = "host/draft.rs"]
mod draft;
