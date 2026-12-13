//! Only the already-visible, finished command output gets a local viewport.
//! Keep the command, exit notice and status in the parent timeline.
use super::*;
use egui::{FontSelection, Id, ScrollArea, WidgetText, scroll_area::ScrollSource};

#[cfg(test)]
mod tests;

const HEIGHT: f32 = 320.;

fn owner(
    target: &crate::app::ThreadTarget<'_>,
    item: &Value,
    clock: (i64, u64),
    provider: &str,
) -> Option<Id> {
    target.resolve()?;
    let id = s(item, "id");
    let run = s(item, "runId");
    let updated = s(item, "updatedAt");
    let completed = s(item, "completedAt");
    let thread = &target.detail["thread"];
    if [id, run, updated, completed, provider]
        .iter()
        .any(|v| v.trim().is_empty())
        || item["threadId"] != target.thread
        || item.get("projectId").is_some_and(|v| v != target.project)
        || item.get("environmentId").is_some_and(|v| v != target.env)
        || item
            .get("sourceThreadId")
            .is_some_and(|v| v != target.thread)
        || !thread["guestShare"].is_null()
        || !thread["handoff"].is_null()
        || !target.row["guestShare"].is_null()
        || !target.row["handoff"].is_null()
        || rows(target.detail, "turnItems")
            .iter()
            .filter(|r| r["id"] == id)
            .count()
            != 1
    {
        return None;
    }
    Some(Id::new((
        "recorded-command",
        target.env,
        target.project,
        target.thread,
        target.generation,
        clock,
        provider,
        run,
        id,
        updated,
        completed,
    )))
}

fn eligible(item: &Value, output: &str) -> bool {
    matches!(s(item, "status"), "completed" | "failed")
        && !output.is_empty()
        && !output.ends_with("\n… output truncated for transport")
        && output.chars().nth(65535).is_none()
        && ["streaming", "truncated", "outputOmitted", "detailOmitted"]
            .iter()
            .all(|key| item.get(*key).is_none_or(|v| v == false))
}

pub(super) fn show(ui: &mut Ui, item: &Value, app: &App) {
    render(ui, item, || {
        owner(
            &app.command_target()?,
            item,
            app.jobs.provider_clock(),
            &app.provider,
        )
    });
}

fn render(ui: &mut Ui, item: &Value, scope: impl FnOnce() -> Option<Id>) {
    let text = s(item, "output");
    if !eligible(item, text) {
        ui.monospace(text);
        return;
    }
    // Measure wrapping at the actual label width/font. No row-count threshold,
    // truncation, duplicate selectable widget, or new ID on the short path.
    let label = WidgetText::from(RichText::new(text).monospace());
    let height = label
        .clone()
        .into_galley(ui, None, ui.available_width(), FontSelection::Default)
        .size()
        .y;
    let Some(key) = (height.is_finite() && height > HEIGHT)
        .then(scope)
        .flatten()
    else {
        ui.label(label);
        return;
    };

    // A hidden or replaced result cannot donate its scroll position or
    // selection to the next visitor. Store only a transient opaque stamp.
    let pass = ui.ctx().cumulative_pass_nr();
    let slot = ui.id().with("command-output-visit");
    let visit = ui.data_mut(|data| {
        let first = data
            .get_temp::<(Id, u64, u64)>(slot)
            .filter(|(id, last, _)| *id == key && last.checked_add(1) == Some(pass))
            .map_or(pass, |(_, _, first)| first);
        data.insert_temp(slot, (key, pass, first));
        key.with(first)
    });
    // push_id consumes the same single outer auto-ID as the original label.
    // The scrollbar is an indicator, not a new Tab target or drag handler.
    ui.push_id(visit, |ui| {
        ScrollArea::vertical()
            .id_salt("output")
            .min_scrolled_height(HEIGHT)
            .max_height(HEIGHT)
            .scroll_source(ScrollSource::MOUSE_WHEEL)
            .show(ui, |ui| ui.label(label));
    });
}
