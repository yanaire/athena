use egui::{
    CentralPanel, Context, Event, Frame, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput,
    Rect, SafeAreaInsets, Shape, Vec2, WidgetType, epaint::MarginF32, output::OutputEvent, pos2,
    vec2,
};
use std::{collections::HashMap, time::Duration};
use t3_mobile_state::{
    Connection, Environment, MobileState, Origin, Shell, Source, ThreadKey, home::*,
};
use t3_mobile_view::{Commands, Empty, Home, Intent, Labels, Shelf};

fn env(id: &str) -> Environment {
    Environment {
        id: id.into(),
        source: Source::Direct,
        enabled: true,
        cache_read: true,
    }
}

fn row(env: &str, id: &str, title: &str) -> HomeThread {
    HomeThread {
        key: ThreadKey::new(env, id).unwrap(),
        title: title.into(),
        project: "private-project-id".into(),
        lineage: Lineage::Listed,
        archived: false,
        continues_as: None,
        activity: Activity::default(),
        placement: Placement::default(),
    }
}

fn snapshot<'a>(environment: &'a Environment, threads: &'a [HomeThread]) -> Snapshot<'a> {
    Snapshot {
        environment,
        shell: Shell::Live,
        connection: Connection::Connected,
        supports_settlement: true,
        supports_snooze: true,
        threads,
    }
}

struct Screen<'a> {
    ctx: Context,
    app: MobileState,
    layout: Layout<'a>,
    filter: Filter<'a>,
    labels: HashMap<ThreadKey, Labels<'a>>,
    size: Vec2,
    insets: MarginF32,
    scope: u64,
    scale: f32,
    commands: Commands,
    empty: Empty,
}

impl<'a> Screen<'a> {
    fn new(snapshots: &[Snapshot<'a>]) -> Self {
        let mut app = MobileState::default();
        assert!(app.try_hide_splash(Duration::ZERO, true, Some(&[])));
        Self {
            ctx: Context::default(),
            app,
            layout: project(snapshots, Filter::default(), 0, str::cmp).unwrap(),
            filter: Filter::default(),
            labels: HashMap::new(),
            size: vec2(390., 844.),
            insets: MarginF32::ZERO,
            scope: 1,
            scale: 1.,
            commands: Commands::default(),
            empty: Empty::default(),
        }
    }

    fn frame(&self, events: Vec<Event>) -> (Option<Intent>, FullOutput) {
        let mut intent = None;
        let raw = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            safe_area_insets: Some(SafeAreaInsets(self.insets)),
            ..Default::default()
        };
        let output = self.ctx.run(raw, |ctx| {
            CentralPanel::default()
                .frame(Frame::NONE.fill(ctx.style().visuals.panel_fill))
                .show(ctx, |ui| {
                    intent = Home {
                        scope: self.scope,
                        layout: &self.layout,
                        filter: self.filter,
                        labels: &self.labels,
                        commands: self.commands,
                        empty: self.empty,
                        text_scale: self.scale,
                    }
                    .show(ui, &self.app);
                });
        });
        assert!(output.platform_output.commands.is_empty());
        (intent, output)
    }

    fn render(&self) -> FullOutput {
        for _ in 0..2 {
            assert_eq!(self.frame(vec![]).0, None);
        }
        self.frame(vec![]).1
    }

    fn pointer(&self, pos: Pos2, pressed: bool) -> (Option<Intent>, FullOutput) {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ])
    }

    fn click(&self, pos: Pos2) -> (Option<Intent>, FullOutput) {
        assert_eq!(self.pointer(pos, true).0, None);
        self.pointer(pos, false)
    }

    fn key(&self, key: Key) -> (Option<Intent>, FullOutput) {
        self.frame(
            [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .collect(),
        )
    }
}

fn rendered(out: &FullOutput) -> impl Iterator<Item = (&str, Rect)> {
    out.shapes.iter().filter_map(|shape| match &shape.shape {
        Shape::Text(node) if !node.galley.text().is_empty() => Some((
            node.galley.text(),
            node.galley.rect.translate(node.pos.to_vec2()),
        )),
        _ => None,
    })
}

fn location(out: &FullOutput, label: &str) -> Rect {
    rendered(out)
        .find(|(s, _)| *s == label)
        .unwrap_or_else(|| panic!("No {label:?}: {:?}", rendered(out).collect::<Vec<_>>()))
        .1
}

#[test]
fn same_thread_id_opens_only_the_tapped_environment_and_scene() {
    let (a, b) = (env("private-a"), env("private-b"));
    let west = [row(&a.id, "private-same", "First")];
    let east = [row(&b.id, "private-same", "Second")];
    let mut screen = Screen::new(&[snapshot(&a, &west), snapshot(&b, &east)]);
    screen.labels.insert(
        east[0].key.clone(),
        Labels {
            environment: "East",
            time: "3m",
            provider: "Codex",
        },
    );
    let out = screen.render();
    assert!(rendered(&out).all(|(s, _)| !s.contains("private")));
    let first = location(&out, "First").center();
    let second = location(&out, "Second").center();
    assert!(location(&out, "East").top() > second.y);
    assert_eq!(
        screen.click(first).0,
        Some(Intent::Open(west[0].key.clone()))
    );
    assert_eq!(
        screen.click(second).0,
        Some(Intent::Open(east[0].key.clone()))
    );
    screen
        .app
        .open_thread(east[0].key.clone(), Origin::Explicit);
    assert!(rendered(&screen.render()).next().is_none());
    assert_eq!(screen.click(first).0, None);
}

#[test]
fn late_release_cannot_select_a_different_thread_or_session() {
    let env = env("a");
    let a = [row("a", "a", "First")];
    let b = [row("a", "b", "Second")];
    let mut screen = Screen::new(&[snapshot(&env, &a)]);
    let pos = location(&screen.render(), "First").center();
    assert_eq!(screen.pointer(pos, true).0, None);
    screen.layout = project(&[snapshot(&env, &b)], screen.filter, 0, str::cmp).unwrap();
    screen.render();
    assert_eq!(screen.pointer(pos, false).0, None);
    assert_eq!(screen.pointer(pos, true).0, None);
    screen.scope = 2;
    screen.render();
    assert_eq!(screen.pointer(pos, false).0, None);
    assert_eq!(screen.click(pos).0, Some(Intent::Open(b[0].key.clone())));
}

#[test]
fn keyboard_and_widget_events_include_label_status_and_exact_selection() {
    let env = env("private-a");
    let mut a = row(&env.id, "private-thread", "Review patch");
    a.activity.pending_approval = true;
    let rows = [a];
    let key = &rows[0].key;
    let mut screen = Screen::new(&[snapshot(&env, &rows)]);
    screen.filter.selected = Some(key);
    screen.labels.insert(
        key.clone(),
        Labels {
            environment: "Desk",
            time: "2m",
            provider: "Codex",
        },
    );
    screen.render();
    let (action, focus) = screen.key(Key::Tab);
    assert_eq!(action, None);
    assert!(focus.platform_output.events.iter().any(|event|
        matches!(event,OutputEvent::FocusGained(info) if info.typ==WidgetType::Button && info.enabled && info.selected==Some(true) && info.label.as_deref()==Some("Review patch · Desk · Needs approval · Codex · 2m"))
    ),"{:?}",focus.platform_output.events);
    let (action, click) = screen.key(Key::Enter);
    assert_eq!(action, Some(Intent::Open(key.clone())));
    assert!(
        click.platform_output.events.iter().any(
            |event| matches!(event,OutputEvent::Clicked(info) if info.typ==WidgetType::Button)
        )
    );
    screen.scope += 1;
    screen.render();
    assert_eq!(screen.key(Key::Enter).0, None);
}

#[test]
fn working_snoozed_settled_clicks_change_only_the_requested_section() {
    let env = env("a");
    let mut a = row("a", "a", "Building");
    a.activity.runtime = Runtime::Running;
    let mut b = row("a", "b", "Paused");
    b.placement.snooze = Some(Snooze {
        until: 500,
        since: Some(0),
        question_at: None,
        runtime_question: false,
        runtime_approval: false,
        runtime_updated_at: None,
    });
    let mut c = row("a", "c", "Archived changes");
    c.placement.settled = true;
    let rows = [a, b, c];
    let snapshots = [snapshot(&env, &rows)];
    let mut screen = Screen::new(&snapshots);
    screen.filter.working_expanded = Some(false);
    for (label, kind, title) in [
        ("Working", Shelf::Working, "Building"),
        ("Snoozed", Shelf::Snoozed, "Paused"),
        ("Settled", Shelf::Settled, "Archived changes"),
    ] {
        screen.layout = project(&snapshots, screen.filter, 0, str::cmp).unwrap();
        let out = screen.render();
        assert!(rendered(&out).all(|(s, _)| s != title && s != "No threads yet"));
        let (intent, click) = screen.click(location(&out, label).center());
        assert_eq!(intent, Some(Intent::Toggle(kind)));
        assert!(click.platform_output.events.iter().any(|event|matches!(event,OutputEvent::Clicked(info) if info.selected==Some(false)&&info.typ==WidgetType::CollapsingHeader)));
        match kind {
            Shelf::Working => screen.filter.working_expanded = Some(true),
            Shelf::Snoozed => screen.filter.snoozed_expanded = true,
            Shelf::Settled => screen.filter.settled_expanded = true,
        }
        screen.layout = project(&snapshots, screen.filter, 0, str::cmp).unwrap();
        let after = screen.render();
        assert_eq!(
            screen.click(location(&after, title).center()).0,
            Some(Intent::Open(
                rows.iter().find(|r| r.title == title).unwrap().key.clone()
            ))
        );
    }
}

#[test]
fn header_and_floating_action_are_explicit_and_never_click_through() {
    let env = env("a");
    let rows = (0..25)
        .map(|i| row("a", &format!("id-{i}"), "One row"))
        .collect::<Vec<_>>();
    let mut screen = Screen::new(&[snapshot(&env, &rows)]);
    screen.commands = Commands {
        environments: true,
        filter: true,
        search: true,
        new_thread: true,
        ..Default::default()
    };
    let out = screen.render();
    assert_eq!(
        screen.click(location(&out, "T3").center()).0,
        Some(Intent::Environments)
    );
    assert_eq!(screen.click(pos2(358., 30.)).0, Some(Intent::Filter));
    assert_eq!(screen.click(pos2(310., 30.)).0, Some(Intent::Search));
    let (action, click) = screen.click(location(&out, "New thread").center());
    assert_eq!(action, Some(Intent::NewThread));
    assert_eq!(
        click
            .platform_output
            .events
            .iter()
            .filter(|e| matches!(e, OutputEvent::Clicked(_)))
            .count(),
        1
    );
    screen.commands = Commands::default();
    let out = screen.render();
    assert!(rendered(&out).all(|(s, _)| s != "New thread"));
    assert_eq!(screen.click(pos2(358., 30.)).0, None);
    assert_eq!(screen.click(pos2(310., 30.)).0, None);
}

#[test]
fn no_environment_has_no_compose_while_connect_is_opt_in() {
    let mut screen = Screen::new(&[]);
    screen.commands.new_thread = true;
    screen.empty = Empty::NoEnvironments;
    let out = screen.render();
    assert!(rendered(&out).any(|(s, _)| s == "No environments connected"));
    assert!(rendered(&out).all(|(s, _)| s != "New thread" && s != "Add environment"));
    screen.commands.add_environment = true;
    let out = screen.render();
    assert_eq!(
        screen.click(location(&out, "Add environment").center()).0,
        Some(Intent::AddEnvironment)
    );
    screen.empty = Empty::Loading;
    let out = screen.render();
    assert!(rendered(&out).all(|(s, _)| s != "New thread" && s != "Add environment"));
    screen.empty = Empty::NoThreads;
    let out = screen.render();
    assert!(rendered(&out).any(|(s, _)| s == "No threads yet"));
    assert_eq!(
        screen.click(location(&out, "New thread").center()).0,
        Some(Intent::NewThread)
    );
}

#[test]
fn resize_safe_area_long_titles_large_text_and_rotation_keep_targets_inside() {
    let env = env("a");
    let long = "한글VeryLongTitleWithoutSpaces".repeat(25);
    let rows = [row("a", "a", &long)];
    let mut screen = Screen::new(&[snapshot(&env, &rows)]);
    screen.commands = Commands {
        filter: true,
        search: true,
        new_thread: true,
        ..Default::default()
    };
    screen.labels.insert(
        rows[0].key.clone(),
        Labels {
            environment: "Environment with a very long name",
            time: "Yesterday",
            provider: "A very long provider",
        },
    );
    for (width, height, scale, top, bottom, sides) in [
        (320., 568., 1.3, 42., 28., 0.),
        (390., 844., 2., 53., 34., 0.),
        (844., 390., 1., 0., 20., 54.),
    ] {
        screen.ctx.set_visuals(if width > 320. {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        screen.size = vec2(width, height);
        screen.scale = scale;
        screen.insets = MarginF32 {
            top,
            bottom,
            left: sides,
            right: sides,
        };
        let out = screen.render();
        let title = location(&out, &long);
        let new = location(&out, "New thread");
        assert!(title.right() < location(&out, "Yesterday").left());
        assert!(title.height() <= 44. * scale);
        assert!(
            location(&out, "Environment with a very long name").right()
                < location(&out, "A very long provider").left()
        );
        let safe =
            Rect::from_min_max(pos2(sides, top), pos2(width - sides, height - bottom)).expand(1.);
        for (label, rect) in rendered(&out) {
            assert!(
                safe.contains_rect(rect),
                "{label} at {rect:?} outside {safe:?}"
            );
        }
        assert_eq!(
            screen.click(title.center()).0,
            Some(Intent::Open(rows[0].key.clone()))
        );
        assert_eq!(screen.click(new.center()).0, Some(Intent::NewThread));
        assert!(out.shapes.iter().any(|s|matches!(&s.shape,Shape::Text(node) if node.galley.text()==long && node.galley.elided && node.galley.rows.len()==2)));
    }
}

#[test]
fn large_text_scroll_keeps_status_and_last_row_clear_of_compose() {
    let env = env("a");
    let rows = (0..18)
        .map(|i| row("a", &format!("{i:02}"), &format!("Review row {i}")))
        .collect::<Vec<_>>();
    let mut screen = Screen::new(&[snapshot(&env, &rows)]);
    screen.size = vec2(320., 568.);
    screen.scale = 1.3;
    screen.commands.new_thread = true;
    for row in &rows {
        screen.labels.insert(
            row.key.clone(),
            Labels {
                environment: "Office",
                provider: "Codex",
                time: "2h",
            },
        );
    }
    let initial = screen.render();
    assert!(rendered(&initial).all(|(s, _)| s != "Review row 17"));
    let button = location(&initial, "New thread");
    assert_eq!(
        screen
            .frame(vec![
                Event::PointerMoved(pos2(80., 260.)),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., -3500.),
                    modifiers: Modifiers::NONE
                }
            ])
            .0,
        None
    );
    for _ in 0..40 {
        assert_eq!(screen.frame(vec![]).0, None);
    }
    let out = screen.render();
    assert_eq!(button, location(&out, "New thread"));
    let last = location(&out, "Review row 17");
    assert!(last.top() > 60.);
    let status = rendered(&out)
        .filter(|(s, _)| *s == "Codex")
        .map(|(_, r)| r)
        .last()
        .unwrap();
    assert!(status.bottom() < button.top() - 16.);
    assert_eq!(screen.click(pos2(50., button.center().y)).0, None);
    assert_eq!(
        screen.click(last.center()).0,
        Some(Intent::Open(rows[17].key.clone()))
    );
}

#[test]
fn header_keyboard_order_is_visual_order_and_disappearing_actions_do_not_fire() {
    let mut screen = Screen::new(&[]);
    screen.commands = Commands {
        environments: true,
        search: true,
        filter: true,
        new_thread: true,
        ..Default::default()
    };
    screen.render();
    for label in [
        "Environments",
        "Search threads",
        "Filter threads",
        "New thread",
    ] {
        let (intent, out) = screen.key(Key::Tab);
        assert_eq!(intent, None);
        assert!(
            out.platform_output.events.iter().any(
                |e| matches!(e,OutputEvent::FocusGained(info) if info.label.as_deref()==Some(label))
            ),
            "{label} {:?}",
            out.platform_output.events
        );
    }
    let new = location(&screen.render(), "New thread").center();
    assert_eq!(screen.pointer(new, true).0, None);
    screen.commands = Commands::default();
    assert_eq!(screen.pointer(new, false).0, None);
    assert_eq!(screen.key(Key::Enter).0, None);
}
