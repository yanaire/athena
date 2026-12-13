use super::*;
use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

const PROMPT: &str = "로컬 예시로 한 문장만 답해 주세요.";
const EDIT: &str = "여기서 수정";

#[test]
fn only_own_plain_turns_take_the_short_path() {
    crate::locale::activate(crate::locale::Language::Korean);
    let turn = json!({"createdBy":"user","inputIntent":"turn_start","text":PROMPT});
    assert!(plain(&turn));
    for (key, value) in [
        ("createdBy", json!("agent")),
        ("createdBy", json!("system")),
        ("createdBy", Value::Null),
        ("inputIntent", json!("queued_turn")),
        ("inputIntent", json!("steer")),
        ("inputIntent", json!("promoted_queued_to_steer")),
        ("context", json!({"guest":{"name":"A","text":"different"}})),
        ("attachments", json!([{"id":"a","name":"note.txt"}])),
        ("freshContext", json!(true)),
        ("text", json!("  \n")),
    ] {
        let mut rich = turn.clone();
        rich[key] = value;
        assert!(!plain(&rich), "{rich}");
    }
}

struct Row {
    bubble: Rect,
    body: Rect,
    lines: usize,
    edit: Option<Rect>,
    clicked: bool,
}

fn frame(ctx: &Context, width: f32, text: &str, editable: bool, events: Vec<Event>) -> Row {
    let mut clicked = false;
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1600.))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| {
                    clicked = bubble(ui, text, editable);
                });
        },
    );
    let label = |name: &str| {
        out.shapes.iter().find_map(|paint| match &paint.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t),
            _ => None,
        })
    };
    let glyphs = label(text).unwrap();
    assert!(!glyphs.galley.elided);
    assert!(glyphs.galley.rows.iter().all(|row| row.pos.x.abs() <= 1.));
    let body = glyphs.galley.rect.translate(glyphs.pos.to_vec2());
    let bubble = out
        .shapes
        .iter()
        .find_map(|paint| match &paint.shape {
            Shape::Rect(r) if r.fill == bubble_color(false) && r.rect.contains_rect(body) => {
                Some(r.rect)
            }
            _ => None,
        })
        .unwrap();
    let edit = label(EDIT).map(|t| t.galley.rect.translate(t.pos.to_vec2()));
    Row {
        bubble,
        body,
        lines: glyphs.galley.rows.len(),
        edit,
        clicked,
    }
}

#[test]
fn short_body_hugs_its_text_and_long_text_wraps_without_clipping() {
    crate::locale::activate(crate::locale::Language::Korean);
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    let short = frame(&ctx, 736., PROMPT, true, vec![]);
    assert_eq!(short.lines, 1);
    assert!(short.bubble.width() < 736. / 2.);
    assert!((short.bubble.width() - short.body.width() - 24.).abs() < 1.);
    let split = frame(
        &ctx,
        264.,
        "This is a sentence that needs to wrap at a word boundary",
        true,
        vec![],
    );
    assert!(split.lines > 1);
    assert!((split.bubble.width() - 264. * 0.8).abs() <= 1.);
    assert!((split.body.left() - split.bubble.left() - 12.).abs() <= 1.);
    for width in [152., 256., 408., 736.] {
        for text in [
            "가나다라마바사".repeat(18) + "\n두 번째 단락.",
            "https://example.org/".to_owned() + &"abcdef12345678".repeat(18),
        ] {
            let row = frame(&ctx, width, &text, true, vec![]);
            assert!(row.lines > 1);
            assert!((row.bubble.right() - width).abs() <= 1.);
            assert!(row.bubble.width() <= width * 0.8 + 1.);
            let edit = frame(
                &ctx,
                width,
                &text,
                true,
                vec![Event::PointerMoved(row.body.center())],
            )
            .edit
            .unwrap();
            assert!(edit.top() > row.bubble.bottom() && edit.left() >= 0. && edit.right() <= width);
        }
    }
}

fn button(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn key(key: Key) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

#[test]
fn only_the_visible_edit_control_can_request_a_rewind() {
    crate::locale::activate(crate::locale::Language::Korean);
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    let draw = |can_edit, events| frame(&ctx, 196., PROMPT, can_edit, events);
    let initial = draw(true, vec![]);
    let pos = draw(true, vec![Event::PointerMoved(initial.body.center())])
        .edit
        .unwrap()
        .center();
    for pressed in [true, false] {
        assert!(!draw(true, button(initial.body.center(), pressed)).clicked);
    }
    assert!(!draw(true, button(pos, true)).clicked);
    let denied = draw(false, button(pos, false));
    assert!(!denied.clicked && denied.edit.is_none());
    draw(true, vec![]);
    assert!(!draw(true, button(pos, true)).clicked);
    assert!(draw(true, button(pos, false)).clicked);
    assert!(!draw(true, vec![]).clicked);

    let other = Context::default();
    crate::theme::apply(&other, false, [61, 91, 203]);
    let tab = |events| frame(&other, 196., PROMPT, true, events).clicked;
    assert!(!tab(vec![]));
    assert!(!tab(key(Key::Tab)));
    assert!(tab(key(Key::Enter)));
    assert!(!tab(vec![]));
}
