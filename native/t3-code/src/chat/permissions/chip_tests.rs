use super::*;
use egui::{Context, Event, ImeEvent, PointerButton, Pos2, RawInput};

fn sample(owner: &str) -> Menu {
    Menu {
        current: "auto".to_owned(),
        items: MODES
            .into_iter()
            .map(|mode| Choice {
                mode,
                denial: (mode == "auto-accept-edits").then_some("blocked"),
            })
            .collect(),
        owner: Id::new(owner),
    }
}
fn pointer(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn key(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        physical_key: None,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}
fn frame(ctx: &Context, menu: &Menu, events: Vec<Event>) -> (Pos2, Option<&'static str>) {
    frame_at(ctx, menu, events, 0.)
}
fn frame_at(
    ctx: &Context,
    menu: &Menu,
    events: Vec<Event>,
    offset: f32,
) -> (Pos2, Option<&'static str>) {
    let mut pos = Pos2::ZERO;
    let mut pick = None;
    let output = ctx.run(
        RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(240.);
                ui.horizontal(|ui| {
                    ui.add_space(offset);
                    menu.chip(ui, muted(), |mode| assert!(pick.replace(mode).is_none()));
                    pos = ui.min_rect().center();
                });
            });
        },
    );
    assert!(output.platform_output.commands.is_empty());
    (pos, pick)
}
#[test]
fn mode_chip_opens_without_mutating_and_only_an_explicit_choice_applies() {
    let ctx = Context::default();
    let menu = sample("visit");
    let pos = frame(&ctx, &menu, vec![]).0;
    for events in [
        vec![Event::PointerMoved(pos), pointer(pos, true)],
        vec![pointer(pos, false)],
        vec![],
        vec![],
        vec![key(Key::ArrowLeft)],
        vec![],
    ] {
        assert_eq!(frame(&ctx, &menu, events).1, None);
    }
    assert!(Popup::is_any_open(&ctx));
    assert_eq!(
        frame(&ctx, &menu, vec![key(Key::Enter)]).1,
        Some("approval-required")
    );
    assert_eq!(frame(&ctx, &menu, vec![]).1, None);
    assert!(!Popup::is_any_open(&ctx));
}
#[test]
fn chip_releases_never_open_on_a_changed_visit_ime_or_unavailable_target() {
    for kind in 0..5 {
        let ctx = Context::default();
        let mut menu = sample("origin");
        let pos = frame(&ctx, &menu, vec![]).0;
        assert_eq!(
            frame(
                &ctx,
                &menu,
                vec![Event::PointerMoved(pos), pointer(pos, true)]
            )
            .1,
            None
        );
        let mut events = vec![pointer(pos, false)];
        match kind {
            0 => menu = sample("another"),
            1 => events.push(Event::Ime(ImeEvent::Commit("가".to_owned()))),
            2 => menu.items.clear(),
            3 => {
                frame(
                    &ctx,
                    &menu,
                    vec![Event::Ime(ImeEvent::Preedit("한".into()))],
                );
            }
            _ => {}
        }
        assert_eq!(
            frame_at(&ctx, &menu, events, if kind == 4 { 4. } else { 0. }).1,
            None
        );
        assert!(!Popup::is_any_open(&ctx));
    }
}
#[test]
fn same_placement_and_following_auto_id_as_the_previous_chip() {
    for width in [250., 710.] {
        let ctx = Context::default();
        let menu = sample("owner");
        let render = |button| {
            let mut result = None;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(width, 320.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Queue");
                            if button {
                                menu.chip(ui, muted(), |_| panic!("unexpected selection"));
                            } else {
                                chip(ui, mode_label(&menu.current), muted());
                            }
                            let next = ui.button("Model");
                            result = Some((ui.min_rect(), next.rect, next.id));
                        });
                    });
                },
            );
            result.unwrap()
        };
        assert_eq!(render(false), render(true));
    }
}

#[test]
fn escape_then_reopen_keeps_radio_focus_and_requires_a_new_activation() {
    let ctx = Context::default();
    let menu = sample("same visit");
    let pos = frame(&ctx, &menu, vec![]).0;
    let release = |key| Event::Key {
        key,
        pressed: false,
        physical_key: None,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    for retry in [false, true] {
        for events in [
            vec![Event::PointerMoved(pos)],
            vec![pointer(pos, true)],
            vec![pointer(pos, false)],
            vec![Event::PointerGone],
            vec![],
            vec![],
        ] {
            assert_eq!(frame(&ctx, &menu, events).1, None);
        }
        assert!(Popup::is_any_open(&ctx));
        assert!(
            ctx.memory(|m| m.focused().is_some()),
            "missing focus on retry={retry}"
        );
        if !retry {
            for event in [key(Key::Escape), release(Key::Escape)] {
                assert_eq!(frame(&ctx, &menu, vec![event]).1, None);
            }
            assert!(!Popup::is_any_open(&ctx));
            assert_eq!(frame(&ctx, &menu, vec![]).1, None);
        }
    }
    for event in [key(Key::ArrowLeft), release(Key::ArrowLeft)] {
        assert_eq!(frame(&ctx, &menu, vec![event]).1, None);
    }
    assert_eq!(
        frame(&ctx, &menu, vec![key(Key::Enter)]).1,
        Some("approval-required")
    );
    assert_eq!(frame(&ctx, &menu, vec![release(Key::Enter)]).1, None);
    assert!(!Popup::is_any_open(&ctx));
}
