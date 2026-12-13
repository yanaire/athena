//! Show the prompt's start time or the reply's update time in spare footer space. A timestamp is
//! decoration, not a selectable label or another entry in keyboard order.
use super::*;
use crate::locale::{message, tr};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime};

pub(super) fn compact(at: NaiveDateTime, today: NaiveDate) -> String {
    // Compare local calendar dates, not elapsed hours around a DST change.
    let time = at.format("%H:%M");
    let age = today.signed_duration_since(at.date()).num_days();
    if age <= 0 {
        time.to_string()
    } else if age == 1 {
        message!("yesterday at {time}", "어제 {time}")
    } else if at.year() == today.year() {
        at.format(tr("%-m/%-d %H:%M", "%-m. %-d. %H:%M"))
            .to_string()
    } else {
        at.format(tr("%-m/%-d/%Y %H:%M", "%Y. %-m. %-d. %H:%M"))
            .to_string()
    }
}

pub(super) fn show(ui: &Ui, item: &Value, id: egui::Id) {
    if item["delivery"] != "async" {
        paint(
            ui,
            &item["updatedAt"],
            id.with("reply-time"),
            egui::Align2::LEFT_CENTER,
        );
    }
}

pub(in crate::chat) fn prompt(ui: &mut Ui, item: &Value, owner: egui::Id) -> bool {
    if item["delivery"] == "async" || item["streaming"] == true {
        return false;
    }
    // Match the feed's startedAt ?? updatedAt. A malformed start must not
    // make an edit look like the original send.
    let stamp = item
        .get("startedAt")
        .filter(|t| !t.is_null())
        .unwrap_or(&item["updatedAt"]);
    let Some(rect) = paint(
        ui,
        stamp,
        owner.with("prompt-time"),
        egui::Align2::RIGHT_CENTER,
    ) else {
        return false;
    };
    // Include the hover target in the row even for a one-word bubble.
    // Use the original attribution Label’s single allocation and automatic ID.
    ui.allocate_space(rect.size());
    true
}

fn paint(ui: &Ui, stamp: &Value, id: egui::Id, anchor: egui::Align2) -> Option<egui::Rect> {
    let space = ui.available_rect_before_wrap();
    if !space.is_positive() || !ui.is_rect_visible(space) {
        return None;
    }
    let at = chrono::DateTime::parse_from_rfc3339(stamp.as_str()?).ok()?;
    let text = compact(
        at.with_timezone(&Local).naive_local(),
        Local::now().date_naive(),
    );
    let galley = ui
        .painter()
        .layout_no_wrap(text, egui::FontId::proportional(12.), muted());
    let rect = anchor.anchor_size(anchor.pos_in_rect(&space), galley.size());
    if !space.contains_rect(rect) || !ui.clip_rect().contains_rect(rect) {
        return None;
    }
    ui.painter().galley(rect.min, galley, muted());
    ui.interact(rect, id, egui::Sense::hover())
        .on_hover_ui(|ui| {
            ui.label(crate::settings::forms::date(stamp));
        });
    Some(rect)
}
