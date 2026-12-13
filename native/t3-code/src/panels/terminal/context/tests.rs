use super::super::{Output, Pane};
use egui::{Context, Event, Id, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use serde_json::json;

fn input(events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(520., 360.))),
        events,
        ..Default::default()
    }
}
fn pointer(point: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos: point,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn enter(pressed: bool) -> Event {
    Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}
fn frame(
    ctx: &Context,
    pane: &mut Pane,
    events: Vec<Event>,
    first: bool,
    visit: Option<Id>,
) -> (Output, Option<Pos2>) {
    let mut captured = Output::default();
    let output = ctx.run(input(events), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut value = pane.paint(ui, 230., first, 13., visit);
            captured.write.push_str(&value.write);
            captured.resize = value.resize.take().or(captured.resize);
            captured.selected |= value.selected;
            captured.focus |= value.focus;
        });
    });
    assert!(output.platform_output.commands.is_empty());
    let jump = output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text)
            if text.galley.text() == crate::locale::tr("Jump to latest", "최신 출력으로 이동") =>
        {
            Some(text.pos + text.galley.size() / 2.)
        }
        _ => None,
    });
    (captured, jump)
}
fn fixture() -> (Context, Pane) {
    let ctx = Context::default();
    let mut pane = Pane::create(18, 34);
    pane.state = json!({"status":"running"});
    frame(&ctx, &mut pane, vec![], true, Some(Id::new(1)));
    for _ in 0..100 {
        pane.parser.process(b"earlier\r\n");
    }
    pane.parser.process(b"\x1b[31mlatest");
    pane.parser.screen_mut().set_scrollback(30);
    pane.pixels = 2.5;
    pane.selection = Some(((0, 1), (0, 3)));
    (ctx, pane)
}
fn menu(ctx: &Context, pane: &mut Pane, vis: Option<Id>) -> Option<Pos2> {
    let p = Pos2::new(86., 47.);
    for events in [
        vec![
            Event::PointerMoved(p),
            pointer(p, PointerButton::Secondary, true),
        ],
        vec![pointer(p, PointerButton::Secondary, false)],
        vec![],
    ] {
        let (out, _) = frame(ctx, pane, events, false, vis);
        assert!(out.write.is_empty() && out.resize.is_none() && !out.selected);
    }
    frame(ctx, pane, vec![], false, vis).1
}

#[test]
fn jump_scrolls_only_the_current_buffer_and_does_not_write() {
    for (status, offset) in [("running", 30), ("exited", 30), ("running", 0)] {
        let (ctx, mut pane) = fixture();
        pane.state["status"] = json!(status);
        pane.parser.screen_mut().set_scrollback(offset);
        let id = Some(Id::new(1));
        let pos = menu(&ctx, &mut pane, id).unwrap();
        for events in [
            vec![
                Event::PointerMoved(pos),
                pointer(pos, PointerButton::Primary, true),
            ],
            vec![pointer(pos, PointerButton::Primary, false)],
        ] {
            let (out, _) = frame(&ctx, &mut pane, events, false, id);
            assert!(out.write.is_empty() && out.resize.is_none() && !out.selected);
        }
        assert_eq!(pane.parser.screen().scrollback(), 0);
        assert!(pane.parser.screen().contents().contains("latest"));
        assert_eq!(pane.selection.is_some(), offset == 0);
        assert_eq!(pane.pixels, if offset == 0 { 2.5 } else { 0. });
    }
}

#[test]
fn a_menu_enter_is_not_shell_input_and_a_new_press_still_works() {
    let (ctx, mut pane) = fixture();
    let id = Some(Id::new(1));
    assert!(menu(&ctx, &mut pane, id).is_some());
    for e in [enter(true), enter(true), enter(false)] {
        let (out, _) = frame(&ctx, &mut pane, vec![e], false, id);
        assert!(out.write.is_empty());
    }
    assert_eq!(pane.parser.screen().scrollback(), 30);
    // An explicit new key press can still reach the shell.
    frame(&ctx, &mut pane, vec![], true, id);
    assert_eq!(
        frame(&ctx, &mut pane, vec![enter(true)], false, id).0.write,
        "\r"
    );
}

#[test]
fn menu_does_not_follow_a_replacement_and_is_absent_for_login() {
    let (ctx, mut pane) = fixture();
    let pos = menu(&ctx, &mut pane, Some(Id::new(1))).unwrap();
    frame(
        &ctx,
        &mut pane,
        vec![
            Event::PointerMoved(pos),
            pointer(pos, PointerButton::Primary, true),
        ],
        false,
        Some(Id::new(1)),
    );
    let (out, jump) = frame(
        &ctx,
        &mut pane,
        vec![pointer(pos, PointerButton::Primary, false)],
        false,
        Some(Id::new(2)),
    );
    assert!(jump.is_none() && out.write.is_empty());
    assert_eq!(pane.parser.screen().scrollback(), 30);
    let (ctx, mut login) = fixture();
    assert!(menu(&ctx, &mut login, None).is_none());
}
