//! The queue still owns run matching, editing and all actions. Only the
//! projected message, never a run or attachment identifier, is previewed.
use super::*;
use crate::locale::tr;
use std::borrow::Cow;

const ATTACHMENT_ONLY: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

fn visible<'a>(msg: &'a Value, text: &'a str) -> Cow<'a, str> {
    let guest = &msg["context"]["guest"];
    let text = if guest.is_null() {
        text
    } else {
        // Don't display the attribution wrapper or the rest of the guest record.
        let Some(words) = guest["text"]
            .as_str()
            .filter(|words| text.ends_with(*words))
        else {
            return tr("Guest message", "게스트 메시지").into();
        };
        words
    };
    let bare = text
        .split_once(':')
        .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("Ultrathink"))
        .map_or(text, |(_, body)| body.trim_start());
    if text.trim().is_empty() || bare == ATTACHMENT_ONLY {
        return tr("Attachments", "첨부 파일").into();
    }
    // No inline chip/legacy payload decoder here. Keep these fields out of
    // both the label and the tooltip, not just the first two visible lines.
    if !(msg["inlineContextLength"].is_null() || msg["inlineContextLength"] == 0)
        || [
            "notification",
            "delegatedCompletion",
            "scheduledTaskId",
            "linkedSender",
            "senderThreadId",
        ]
        .iter()
        .any(|key| !msg[*key].is_null())
        || msg["createdBy"]
            .as_str()
            .is_some_and(|author| author != "user")
        || [
            "t3-context:",
            "<terminal_context",
            "<element_context",
            "<preview_annotation",
            "<review_comment",
            "[Triggered by schedule task:",
        ]
        .iter()
        .any(|marker| text.contains(marker))
    {
        return tr("Message with context", "문맥이 포함된 메시지").into();
    }
    if text.contains("](") {
        return labels(text)
            .map(Cow::Owned)
            .unwrap_or_else(|| tr("Message with context", "문맥이 포함된 메시지").into());
    }
    text.into()
}

// Keep the surrounding source byte-for-byte. Use the same Markdown parser
// as the transcript, never its hyperlink/file widgets or link destinations.
fn labels(text: &str) -> Option<String> {
    use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

    // This is a per-frame, two-line preview; avoid parsing a pasted document.
    if text.len() > 64 * 1024 {
        return None;
    }
    let mut events = Parser::new(text).into_offset_iter();
    if events.reference_definitions().iter().next().is_some() {
        return None;
    }
    let mut start = 0;
    let mut out = String::new();
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Paragraph)
            | Event::End(TagEnd::Paragraph)
            | Event::Text(_)
            | Event::SoftBreak
            | Event::HardBreak => continue,
            Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                ..
            }) => {}
            _ => return None,
        }
        let (Event::Text(label), _) = events.next()? else {
            return None;
        };
        let (Event::End(TagEnd::Link), _) = events.next()? else {
            return None;
        };
        if label.trim().is_empty()
            || label.encode_utf16().count() > 200
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-()".contains(c))
        {
            return None;
        }
        out.push_str(text.get(start..range.start)?);
        out.push_str(&label);
        start = range.end;
    }
    out.push_str(text.get(start..)?);
    // An inline-looking destination missed by the parser is never plain text.
    (start != 0 && !out.contains("](")).then_some(out)
}

pub(super) fn show(ui: &mut Ui, msg: &Value, text: &str) {
    let text = visible(msg, text);
    let text = text.as_ref();
    // Keep the existing menu slot. Two 58pt previews and the 4pt row gap
    // fit the queue's 120pt scroll area without hiding the next message.
    let slot = (ui.available_width() - 64.).max(80.);
    let limit = slot.min(ui.max_rect().width() * 0.8);
    let pad = 13.;
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontSelection::Default.resolve(ui.style()),
        muted(),
        (limit - pad * 2.).max(1.),
    );
    job.sections[0].format.line_height = Some(20.);
    job.wrap.max_rows = 2;
    let body = ui.painter().layout_job(job);
    let size = vec2(slot, (body.size().y + 18.).min(58.));
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.add_space(pad);
        let label = ui.add(egui::Label::new(body).show_tooltip_when_elided(false));
        let rect = label
            .rect
            .expand2(vec2(pad, (size.y - label.rect.height()) * 0.5));
        if ui.is_rect_visible(rect) {
            let mut path = Vec::new();
            egui::epaint::tessellator::path::rounded_rectangle(
                &mut path,
                rect.shrink(0.5),
                15.5.into(),
            );
            path.push(path[0]);
            ui.painter().extend(egui::Shape::dashed_line(
                &path,
                Stroke::new(1_f32, muted().gamma_multiply(0.4)),
                3.,
                3.,
            ));
        }
        label.on_hover_text(text);
    });
}
