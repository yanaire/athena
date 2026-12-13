//! Only the visible words of an ordinary, authored prompt are copyable here.
//! Context fragments, generated instructions and attachments have separate semantics.
use super::*;
use egui::{Event, Id, Key, PointerButton, Rect, Sense, Ui, WidgetInfo, WidgetType};

pub(super) fn target(item: &Value, generation: u64) -> Option<Id> {
    // plain() selected the bubble. Exclude legacy wrappers as well as current
    // context records: never put a hidden context payload on the clipboard.
    let text = s(item, "text");
    if item["type"] != "user_message"
        || !super::plain(item)
        || !matches!(s(item, "creationSource"), "web" | "mobile")
        || !item["context"].is_null()
        || !(item["inlineContextLength"].is_null() || item["inlineContextLength"] == 0)
        || !item["attachments"].is_null() && !item["attachments"].is_array()
        || [
            "scheduledTaskId",
            "notification",
            "delegatedCompletion",
            "linkedSender",
            "senderThreadId",
        ]
        .iter()
        .any(|key| !item[*key].is_null())
        || [
            "t3-context:",
            "<terminal_context",
            "<element_context",
            "<preview_annotation",
            "<review_comment",
            "\u{fffc}",
            "[Triggered by schedule task:",
            "[User attached one or more files without additional text.",
        ]
        .iter()
        .any(|marker| text.contains(marker))
    {
        return None;
    }
    let valid = |key: &str| item[key].as_str().filter(|v| !v.trim().is_empty());
    Some(Id::new((
        "copy-own-prompt",
        generation,
        valid("threadId")?,
        valid("id")?,
        valid("messageId")?,
        valid("updatedAt")?,
    )))
}

// The row lays out right-to-left. Reserve the right edge now, but register
// the button after Edit, preserving Edit's auto ID and original Tab order.
pub(super) fn reserve(ui: &mut Ui) -> Rect {
    if ui.available_width() < 180. {
        ui.spacing_mut().button_padding.x = ui.spacing().button_padding.x.min(4.);
        ui.spacing_mut().item_spacing.x = 4.;
    }
    let rect = Rect::from_center_size(
        ui.next_widget_position() - vec2(12., 0.),
        vec2(24., ui.spacing().interact_size.y),
    );
    ui.expand_to_include_rect(rect);
    ui.add_space(26.);
    rect
}

pub(super) fn clicked(ui: &mut Ui, rect: Rect, id: Id, active: bool) -> bool {
    let hint = crate::locale::tr("Copy message", "메시지 복사");
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), hint));
    if !active || !ui.clip_rect().contains(rect.center()) {
        return false;
    }
    let r = r
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    let p = ui.painter();
    let hot = r.hovered() || r.has_focus();
    if hot {
        p.rect_filled(rect, 4., hover_fill());
    }
    let stroke = Stroke::new(1.25_f32, if hot { ink() } else { muted() });
    let front = Rect::from_center_size(rect.center() + vec2(1.5, 1.5), vec2(9., 9.));
    p.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Inside);
    let back = front.translate(vec2(-3., -3.));
    p.add(egui::Shape::line(
        vec![
            back.left_bottom() + vec2(1., 0.),
            back.left_bottom(),
            back.left_top(),
            back.right_top(),
            back.right_top() + vec2(0., 1.),
        ],
        stroke,
    ));
    r.clicked()
        && (!r.clicked_by(PointerButton::Primary)
            || r.interact_pointer_pos()
                .is_some_and(|pos| r.interact_rect.contains(pos)))
}

// egui can attribute two clicks from one input batch to just the last
// widget. Do not interpret a mixed Edit/Copy gesture as either action.
pub(super) fn single_action(ui: &Ui) -> bool {
    ui.input(|input| {
        let mut releases = 0;
        let mut pressed = 0;
        let mut keys = 0;
        for event in &input.raw.events {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: down,
                    ..
                } => {
                    if *down {
                        pressed += 1
                    } else {
                        releases += 1
                    }
                }
                Event::Key {
                    key: Key::Enter | Key::Space,
                    pressed: true,
                    repeat: false,
                    ..
                } => keys += 1,
                Event::Copy
                | Event::Cut
                | Event::Paste(_)
                | Event::Ime(_)
                | Event::MouseWheel { .. }
                | Event::PointerButton { .. }
                | Event::Key { pressed: true, .. }
                | Event::WindowFocused(false) => return false,
                _ => {}
            }
        }
        input.focused
            && !input.pointer.any_down()
            && matches!((pressed, releases, keys), (0 | 1, 1, 0) | (0, 0, 0 | 1))
    })
}
