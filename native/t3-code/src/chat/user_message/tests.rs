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
    displayed: String,
    toggle: Option<Rect>,
    footer: Vec<(String, Rect)>,
    edit: Option<Rect>,
    clicked: bool,
    copy: Option<Rect>,
    copied: Vec<String>,
}

fn frame(ctx: &Context, width: f32, text: &str, editable: bool, events: Vec<Event>) -> Row {
    draw(ctx, width, &prompt(text), editable, 1, events)
}

fn draw(
    ctx: &Context,
    width: f32,
    item: &Value,
    editable: bool,
    generation: u64,
    events: Vec<Event>,
) -> Row {
    render(
        ctx,
        width,
        item,
        editable,
        Visit {
            environment: "local",
            thread: "thread",
            generation,
            reveal: false,
        },
        events,
    )
}

fn render(
    ctx: &Context,
    width: f32,
    item: &Value,
    editable: bool,
    visit: Visit<'_>,
    events: Vec<Event>,
) -> Row {
    let generation = visit.generation;
    let text = s(item, "text");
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
                    clicked = bubble(ui, item, editable, visit, Default::default());
                });
        },
    );
    let label = |name: &str| {
        out.shapes.iter().find_map(|paint| match &paint.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t),
            _ => None,
        })
    };
    let glyphs = label(text)
        .or_else(|| {
            label(crate::locale::tr("Show full message", "전체 메시지 표시"))?;
            out.shapes.iter().find_map(|paint| match &paint.shape {
                Shape::Text(t)
                    if !t.galley.text().is_empty() && text.starts_with(t.galley.text()) =>
                {
                    Some(t)
                }
                _ => None,
            })
        })
        .unwrap();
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
    let edit = label(crate::locale::tr("Edit from here", EDIT))
        .map(|t| t.galley.rect.translate(t.pos.to_vec2()));
    Row {
        bubble,
        body,
        lines: glyphs.galley.rows.len(),
        displayed: glyphs.galley.text().to_owned(),
        toggle: label(crate::locale::tr("Show full message", "전체 메시지 표시"))
            .or_else(|| label(crate::locale::tr("Show less", "간략히 보기")))
            .map(|t| t.galley.rect.translate(t.pos.to_vec2())),
        footer: out
            .shapes
            .iter()
            .filter_map(|p| match &p.shape {
                Shape::Text(t) if t.pos.y >= bubble.bottom() => Some((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect(),
        edit,
        clicked,
        copy: copy::target(item, generation)
            .and_then(|id| ctx.read_response(id))
            .map(|r| r.rect),
        copied: out
            .platform_output
            .commands
            .into_iter()
            .filter_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            })
            .collect(),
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

fn prompt(text: &str) -> Value {
    json!({"type":"user_message","createdBy":"user","inputIntent":"turn_start","creationSource":"web","id":"row","threadId":"thread","messageId":"msg","updatedAt":"stable","attachments":[],"text":text})
}

#[test]
fn copy_is_limited_to_the_visible_text_of_ordinary_turns() {
    for (key, value) in [
        ("creationSource", json!("mcp")),
        ("createdBy", json!("agent")),
        ("createdBy", json!("system")),
        ("inputIntent", json!("queued_turn")),
        ("inputIntent", json!("steer")),
        ("freshContext", json!(true)),
        ("context", json!({"guest":{"text":"guest"}})),
        ("context", json!({"records":[]})),
        ("attachments", json!([{"id":"a"}])),
        ("attachments", json!({})),
        ("inlineContextLength", json!(7)),
        ("scheduledTaskId", json!("task")),
        ("linkedSender", json!({})),
        ("text", json!(" ")),
        ("text", json!("x\n<terminal_context>")),
        ("text", json!("[alias](t3-context://item)")),
        ("id", Value::Null),
        ("messageId", json!("")),
        ("threadId", json!(" ")),
        ("updatedAt", Value::Null),
        ("type", json!("assistant_message")),
    ] {
        let mut item = prompt(PROMPT);
        item[key] = value;
        assert!(copy::target(&item, 1).is_none(), "{key}");
    }
    let mut mobile = prompt(PROMPT);
    mobile["creationSource"] = json!("mobile");
    assert!(copy::target(&mobile, 1).is_some());
}

#[test]
fn copy_keeps_exact_text_and_edit_order_at_narrow_widths() {
    use crate::locale::Language::{English, Korean};
    let text = "  한 줄 👩‍🔬\n**Second line**  ";
    for language in [English, Korean] {
        crate::locale::activate(language);
        for width in [152., 196., 264., 408., 736.] {
            for editable in [false, true] {
                let ctx = Context::default();
                crate::theme::apply(&ctx, false, [61, 91, 203]);
                let show = |events| frame(&ctx, width, text, editable, events);
                let idle = show(vec![]);
                let visible = show(vec![Event::PointerMoved(idle.body.center())]);
                let rect = visible.copy.unwrap();
                assert_eq!((idle.bubble, idle.body), (visible.bubble, visible.body));
                assert!(
                    rect.left() >= 0.
                        && rect.right() <= width
                        && rect.top() >= idle.bubble.bottom()
                );
                assert_eq!(visible.edit.is_some(), editable);
                if let Some(edit) = visible.edit {
                    assert!(edit.right() < rect.left());
                }
                assert!(show(button(rect.center(), true)).copied.is_empty());
                let done = show(button(rect.center(), false));
                assert!(!done.clicked);
                assert_eq!(done.copied, [text]);
                assert!(show(vec![]).copied.is_empty());
            }
        }
    }
}

#[test]
fn copy_has_its_own_keyboard_target_and_cannot_follow_another_visit() {
    crate::locale::activate(crate::locale::Language::English);
    for editable in [true, false] {
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        let show = |events| frame(&ctx, 408., PROMPT, editable, events);
        show(vec![]);
        if editable {
            show(key(Key::Tab));
        }
        show(key(Key::Tab));
        let enter = show(key(Key::Enter));
        assert!(!enter.clicked);
        assert_eq!(enter.copied, [PROMPT]);
    }
    let item = prompt(PROMPT);
    for change in ["messageId", "updatedAt", "threadId", "visit"] {
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        let show = |item, visit, events| draw(&ctx, 408., item, true, visit, events);
        let pos = show(&item, 1, vec![]).copy.unwrap().center();
        show(&item, 1, button(pos, true));
        let mut next = item.clone();
        let visit = if change == "visit" {
            3
        } else {
            next[change] = json!("next");
            1
        };
        let released = show(&next, visit, button(pos, false));
        assert!(!released.clicked && released.copied.is_empty());
    }
}

#[test]
fn copy_respects_selection_and_competing_input() {
    crate::locale::activate(crate::locale::Language::English);
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    let show = |events| frame(&ctx, 408., PROMPT, true, events);
    let row = show(vec![]);
    let hit = row.copy.unwrap().center();
    let edit = show(vec![Event::PointerMoved(hit)]).edit.unwrap().center();
    for (left, right) in [(edit, hit), (hit, edit)] {
        let mut events = button(left, true);
        events.extend(button(left, false));
        events.extend(button(right, true));
        events.extend(button(right, false));
        let mixed = show(events);
        assert!(!mixed.clicked && mixed.copied.is_empty());
    }
    let begin = row.body.left_center() + vec2(2., 0.);
    show(button(begin, true));
    let moved = show(vec![Event::PointerMoved(row.body.center())]);
    let selected = show(button(row.body.center(), false));
    assert!(moved.copied.is_empty() && selected.copied.is_empty());
    let selection = show(vec![Event::Copy]);
    assert_eq!(selection.copied.len(), 1);
    assert_ne!(selection.copied[0], PROMPT);
    show(button(hit, true));
    let mut scroll = button(hit, false);
    scroll.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0., 80.),
        modifiers: Modifiers::NONE,
    });
    let canceled = show(scroll);
    assert!(!canceled.clicked && canceled.copied.is_empty());
    show(button(hit, true));
    let mut ime = button(hit, false);
    ime.push(Event::Ime(egui::ImeEvent::Enabled));
    assert!(show(ime).copied.is_empty());
}

mod fold;

mod time;
