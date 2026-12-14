use super::*;
use egui::{CentralPanel, Context, Event, Id, Pos2, RawInput, Shape, TextEdit, vec2};

const DOCUMENT: &str = "alpha\r\n바나나 content with many small words which wrap and are still one logical line\nomega\n";

struct Scene<'a> {
    width: f32,
    id: usize,
    body: &'a mut String,
    requested: Option<u64>,
    complete: bool,
    type_x: bool,
}

fn render(ctx: &Context, frame: Scene<'_>) -> (Id, Rect, Vec<Rect>) {
    let Scene {
        width,
        id,
        body,
        requested,
        complete,
        type_x,
    } = frame;
    let mut editor_id = Id::NULL;
    let mut full = Rect::NOTHING;
    let output = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.))),
            events: if type_x {
                vec![Event::Text("x".to_owned())]
            } else {
                vec![]
            },
            ..Default::default()
        },
        |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let mut margin = Margin::symmetric(4, 2);
                let available = ui.available_width();
                let gutter = reserve(ui, available, 4, &mut margin);
                let editor = TextEdit::multiline(&mut *body)
                    .id(Id::new(("mock-editor", id)))
                    .font(TextStyle::Monospace)
                    .margin(margin)
                    .frame(false)
                    .desired_width(available - margin.sum().x)
                    .code_editor();
                let (edit, _) = show(ui, editor, gutter, requested, complete);
                editor_id = edit.response.id;
                full = edit.response.rect;
                edit.response.request_focus();
                assert_eq!(edit.galley.text(), body.as_str());
            });
        },
    );
    assert!(output.platform_output.commands.is_empty());
    let mut result = Vec::new();
    let mut painted = false;
    for p in output.shapes {
        match p.shape {
            Shape::Rect(r) if r.fill == crate::theme::pale_overlay() => {
                assert!(!painted, "mark must stay underneath glyphs");
                result.push(r.rect);
            }
            Shape::Text(t) if t.galley.text() == body.as_str() => painted = true,
            _ => {}
        }
    }
    assert!(painted);
    (editor_id, full, result)
}

#[test]
fn reveal_tracks_just_one_logical_line_as_its_visual_rows_change() {
    let ctx = Context::default();
    let mut body = DOCUMENT.to_owned();
    let mut step = |width, target| {
        render(
            &ctx,
            Scene {
                width,
                id: 0,
                body: &mut body,
                requested: target,
                complete: true,
                type_x: false,
            },
        )
    };
    let (id, rect, plain) = step(600., None);
    assert!(plain.is_empty());
    let (same, again, wide) = step(600., Some(2));
    assert_eq!((same, again), (id, rect));
    assert_eq!(wide.len(), 1);
    let (_, _, narrow) = step(208., None);
    assert_eq!(narrow.len(), 1);
    assert!(narrow[0].height() > wide[0].height() * 1.5);
    let (_, _, bottom) = step(208., Some(4));
    assert_eq!(bottom.len(), 1);
    assert!(bottom[0].top() > narrow[0].bottom());
    for line in [0, 5, u64::MAX] {
        assert!(step(208., Some(line)).2.is_empty());
    }
    assert_eq!(body, DOCUMENT);
}

#[test]
fn edits_reloads_and_incomplete_views_do_not_resurrect_an_old_mark() {
    let ctx = Context::default();
    let mut body = DOCUMENT.to_owned();
    let mut band = |id, requested, complete, type_x| {
        !render(
            &ctx,
            Scene {
                width: 420.,
                id,
                body: &mut body,
                requested,
                complete,
                type_x,
            },
        )
        .2
        .is_empty()
    };
    assert!(band(0, Some(2), true, false));
    assert!(!band(1, None, true, false));
    assert!(!band(0, None, true, false));
    assert!(!band(0, Some(2), false, false));
    assert!(!band(0, None, true, false));
    assert!(band(0, Some(3), true, false));
    let _ = ctx.run(Default::default(), |_| {});
    assert!(!band(0, None, true, false));
    assert!(band(0, Some(2), true, false));
    assert!(!band(0, None, true, true));
    assert!(!band(0, None, true, false));
    assert_eq!(body.len(), DOCUMENT.len() + 1);
}
