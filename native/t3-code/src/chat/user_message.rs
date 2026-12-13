//! Own, plain turns use a content-sized bubble, as in TimelineUserMessageRow.
//! Keep the existing status, attribution and file controls on rich rows.
use super::*;

pub(super) fn plain(item: &Value) -> bool {
    item["createdBy"] == "user"
        && item["inputIntent"] == "turn_start"
        && item["freshContext"] != true
        && item["context"]["guest"].is_null()
        && rows(item, "attachments").is_empty()
        && !s(item, "text").trim().is_empty()
}

pub(super) fn bubble(ui: &mut Ui, text: &str, editable: bool) -> bool {
    let previous = ui.response().rect;
    ui.with_layout(Layout::top_down(Align::RIGHT), |ui| {
        ui.set_max_width(ui.available_width() * 0.8);
        let bubble = Frame::new()
            .fill(bubble_color(ui.visuals().dark_mode))
            .corner_radius(16)
            .inner_margin(12);
        // Align the whole bubble to the right, not the text on each line.
        // Let egui wrap long words and keep its usual selectable Label.
        // ChatMarkdown uses text-sm with leading-relaxed in the pinned UI.
        let size = egui::TextStyle::Body.resolve(ui.style()).size;
        let body = egui::WidgetText::from(RichText::new(text).line_height(Some(size * 1.625)))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Wrap),
                (ui.available_width() - bubble.total_margin().sum().x).max(1.),
                egui::TextStyle::Body,
            );
        ui.spacing_mut().item_spacing.y = 4.;
        // A line broken at whitespace is shorter than the CSS wrap width.
        // Keep a wrapped paragraph at that width; explicitly short lines
        // (for example a two-line address) still hug their content.
        let soft_wrapped = body.rows.len() > text.split('\n').count();
        let width = (ui.available_width() - bubble.total_margin().sum().x).max(1.);
        bubble.show(ui, |ui| {
            if soft_wrapped {
                ui.set_min_width(width);
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| ui.label(body));
            } else {
                ui.label(body);
            }
        });

        // Keep the keyboard target in the layout even when its toolbar is at rest.
        let active = super::assistant_message::engaged(ui, previous)
            || super::assistant_message::engaged(ui, ui.min_rect());
        ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Button);
        ui.horizontal_wrapped(|ui| {
            if !active {
                ui.set_opacity(0.);
            }
            let edit = editable
                && ui
                    .small_button(crate::locale::tr("Edit from here", "여기서 수정"))
                    .clicked()
                && active;
            caption(ui, crate::locale::tr("You", "나"));
            edit
        })
        .inner
    })
    .inner
}

fn bubble_color(dark: bool) -> egui::Color32 {
    if dark {
        side()
    } else {
        egui::Color32::from_rgb(235, 235, 237)
    }
}

#[cfg(test)]
mod tests;
