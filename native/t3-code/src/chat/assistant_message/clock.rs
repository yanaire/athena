//! Show the reply's update time in spare footer space. A timestamp is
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
    let space = ui.available_rect_before_wrap();
    if !space.is_positive() || !ui.is_rect_visible(space) || item["delivery"] == "async" {
        return;
    }
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(s(item, "updatedAt")) else {
        return;
    };
    let text = compact(
        at.with_timezone(&Local).naive_local(),
        Local::now().date_naive(),
    );
    let galley = ui
        .painter()
        .layout_no_wrap(text, egui::FontId::proportional(12.), muted());
    let rect = egui::Align2::LEFT_CENTER.anchor_size(space.left_center(), galley.size());
    if !space.contains_rect(rect) || !ui.clip_rect().contains_rect(rect) {
        return;
    }
    ui.painter().galley(rect.min, galley, muted());
    ui.interact(rect, id.with("reply-time"), egui::Sense::hover())
        .on_hover_ui(|ui| {
            ui.label(crate::settings::forms::date(&item["updatedAt"]));
        });
}
