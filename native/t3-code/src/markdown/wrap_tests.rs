use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Event, Id, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

struct Reading {
    rows: usize,
    copy: Pos2,
    toggle: Option<Rect>,
    copied: Vec<String>,
}
fn draw(ctx: &Context, width: f32, owner: Option<Id>, source: &str, events: Vec<Event>) -> Reading {
    let out = ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 680.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| code_block(ui, "rust", source, owner, false));
        },
    );
    let text = |value: &str| {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == value => Some(t),
                _ => None,
            })
            .unwrap()
    };
    let body = text(source.trim_end());
    let copy = text(tr("Copy code", "코드 복사"));
    Reading {
        rows: body.galley.rows.len(),
        copy: copy.galley.rect.translate(copy.pos.to_vec2()).center(),
        toggle: owner
            .and_then(|id| ctx.read_response(id.with("code-wrap-button")))
            .map(|r| r.rect),
        copied: out
            .platform_output
            .commands
            .into_iter()
            .map(|cmd| match cmd {
                egui::OutputCommand::CopyText(text) => text,
                _ => panic!("unexpected command"),
            })
            .collect(),
    }
}

fn mouse(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        },
    ]
}
fn key(key: Key) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .collect()
}

#[test]
fn only_scoped_replies_wrap_and_copy_preserves_spaces_before_the_final_lf() {
    let source = "   한글試験🙂https://example.test/".repeat(8) + "  \n";
    for language in [Language::English, Language::Korean] {
        activate(language);
        for width in [152., 264., 520.] {
            let ctx = Context::default();
            crate::theme::apply(&ctx, false, [61, 91, 203]);
            let old = draw(&ctx, width, None, &source, vec![]);
            assert!(old.toggle.is_none() && old.rows == 1);
            let show = |events| draw(&ctx, width, Some(Id::new("a")), &source, events);
            let row = show(vec![]);
            assert!(row.rows > 1);
            assert_eq!(row.copy, old.copy);
            let button = row.toggle.unwrap();
            assert!(button.left() >= 0. && button.right() <= width && !button.contains(row.copy));
            for pressed in [true, false] {
                assert!(show(mouse(button.center(), pressed)).copied.is_empty());
            }
            assert_eq!(show(vec![]).rows, 1);
            show(mouse(row.copy, true));
            assert_eq!(
                show(mouse(row.copy, false)).copied,
                [source.strip_suffix('\n').unwrap()]
            );
            assert_eq!(show(vec![]).rows, 1);
        }
    }
}

#[test]
fn header_keeps_copy_first_and_wrap_is_local_to_the_block() {
    activate(Language::English);
    let ctx = Context::default();
    let text = "x".repeat(80);
    let show = |id, text: &str, events| draw(&ctx, 230., Some(Id::new(id)), text, events);
    let a = |events| show("a", &text, events);
    assert!(a(vec![]).rows > 1);
    a(key(Key::Tab));
    assert_eq!(a(key(Key::Enter)).copied, [text.as_str()]);
    a(key(Key::Tab));
    let switched = a(key(Key::Enter));
    assert!(switched.copied.is_empty() && switched.rows == 1);
    assert_eq!(show("a", &format!("{text}tail"), vec![]).rows, 1);
    assert!(show("b", &text, vec![]).rows > 1);
}

#[test]
fn changed_owner_and_mixed_clicks_do_not_copy_or_toggle() {
    activate(Language::English);
    let text = "y".repeat(90);
    let ctx = Context::default();
    let show = |id, e| draw(&ctx, 250., Some(Id::new(id)), &text, e);
    let row = show("a", vec![]);
    let toggle = row.toggle.unwrap().center();
    for pos in [row.copy, toggle] {
        show("a", vec![]);
        show("a", mouse(pos, true));
        let other = show("b", mouse(pos, false));
        assert!(other.rows > 1 && other.copied.is_empty());
    }
    show("a", vec![]);
    for (a, b) in [(row.copy, toggle), (toggle, row.copy)] {
        let mut events = mouse(a, true);
        events.extend(mouse(a, false));
        events.extend(mouse(b, true));
        events.extend(mouse(b, false));
        let result = show("a", events);
        assert!(result.rows > 1 && result.copied.is_empty());
    }
}

#[test]
fn copy_excludes_one_final_lf_only_for_reply_code() {
    for (source, reply) in [
        ("  한글 🙂\t \n", "  한글 🙂\t "),
        ("one\ntwo\n\n", "one\ntwo\n"),
        ("keep\r\n", "keep\r"),
        ("no LF  ", "no LF  "),
    ] {
        for (owner, expected) in [(Some(Id::new("reply")), reply), (None, source)] {
            let ctx = Context::default();
            let show = |events| draw(&ctx, 310., owner, source, events);
            let pos = show(vec![]).copy;
            assert!(show(mouse(pos, true)).copied.is_empty());
            assert_eq!(show(mouse(pos, false)).copied, [expected]);
            assert!(show(vec![]).copied.is_empty());
        }
    }
}
