//! Only the visible words of an ordinary, authored prompt are copyable here.
//! Context fragments, generated instructions and attachments have separate semantics.
pub(super) use super::super::copy_button::{clicked, single_action};
use super::*;
use egui::{Id, Rect, Ui};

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
