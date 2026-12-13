//! Direct, already-loaded ordinary forks. Opening the menu never fetches
//! a family, creates a branch, or merges its context.
use super::*;
use crate::app::{ThreadTarget, title_of};
use egui::{Event, Id, Key, PointerButton, Rect};
use std::{cmp::Reverse, collections::HashMap};

#[cfg(test)]
mod tests;

pub(super) fn local(t: &Value, owner: &ThreadTarget<'_>) -> bool {
    let id = s(t, "id");
    !id.is_empty()
        && id.trim() == id
        && t["projectId"] == owner.project
        && t.get("environmentId").is_none_or(|env| env == owner.env)
        && t.get("archivedAt") == Some(&Value::Null)
        && t["deletedAt"].is_null()
        && !s(t, "updatedAt").trim().is_empty()
        && t["lineage"]["workflowStep"] != true
        && t["lineage"]["sideChat"] != true
        && t["lineage"]["relationshipToParent"] != "subagent"
        && [
            "workflowRun",
            "delegatedFrom",
            "linkOrigin",
            "handoff",
            "guestShare",
            "pendingRuntimeRequest",
        ]
        .iter()
        .all(|key| t[*key].is_null())
}

fn children<'a>(owner: &ThreadTarget<'a>) -> Vec<&'a Value> {
    let root = s(&owner.row["lineage"], "rootThreadId");
    if root.trim().is_empty() {
        return vec![];
    }
    let all = rows(owner.shell, "threads");
    let mut result = all
        .iter()
        .filter(|t| {
            let lineage = &t["lineage"];
            let source = &t["forkedFrom"];
            // A run reference takes precedence in T3. Never guess between
            // two different parents or trust a partial source reference.
            lineage["parentThreadId"] == owner.thread
                && lineage["relationshipToParent"] == "fork"
                && lineage["sideChat"] == false
                && lineage["rootThreadId"] == root
                && t["id"] != owner.thread
                && t["id"] != root
                && t["id"] != owner.row["lineage"]["parentThreadId"]
                && local(t, owner)
                && (source.is_null()
                    || (source["type"] == "run"
                        && source["threadId"] == owner.thread
                        && !s(source, "runId").trim().is_empty()))
        })
        .collect::<Vec<_>>();
    if !result.is_empty() {
        let mut counts: HashMap<_, usize> = result.iter().map(|t| (s(t, "id"), 0)).collect();
        for row in all {
            if let Some(n) = counts.get_mut(s(row, "id")) {
                *n += 1;
            }
        }
        result.retain(|row| counts[s(row, "id")] == 1);
        result.sort_by_cached_key(|&row| {
            (
                Reverse(t3_server::awareness::time(row, "createdAt")),
                s(row, "id"),
            )
        });
    }
    result
}

fn available<'a>(app: &'a App, ui: &Ui) -> Option<(Id, Vec<&'a Value>)> {
    let ctx = ui.ctx();
    let clock = app.jobs.provider_clock();
    let popup = ui.layer_id().id;
    if !egui::Popup::is_id_open(ctx, popup)
        || app.thread_navigation_blocked()
        || app.jobs.busy(Job::ModeLimits)
        || app.composer_covered()
        || app.commands.ime_active()
        || app.commands.find
        || app.commands.palette
        || app.commands.picker.open()
        || app.rename.is_some()
        || app.stash_open
        || app.guest.dialog_open()
        || app.inbox.tag_dialog_open()
        || app.tools.review.dialog_open()
        || app.forge.open()
        || app.outputs_sheet_layout(ctx)
        || ctx.memory(|m| m.top_modal_layer().is_some())
    {
        return None;
    }
    let target = app.command_target()?;
    let project = app.settings.ready_checkout(&target)?;
    let current = &target.detail["thread"];
    if !local(target.row, &target)
        || !local(current, &target)
        || current["lineage"] != target.row["lineage"]
        || current["updatedAt"] != target.row["updatedAt"]
    {
        return None;
    }
    let list = children(&target);
    if list.is_empty() {
        return None;
    }
    let key = popup.with((
        "fork-list",
        target.generation,
        target.env,
        target.project,
        (s(project, "workspaceRoot"), s(current, "worktreePath")),
        target.thread,
        s(current, "updatedAt"),
        clock,
        (&app.provider, &app.model, &app.runtime),
        target.shell["snapshotSequence"].as_u64()?,
        crate::locale::is_ko(),
    ));
    Some((
        list.iter().fold(key, |k, t| {
            k.with((
                s(t, "id"),
                s(t, "createdAt"),
                s(t, "updatedAt"),
                s(t, "worktreePath"),
            ))
        }),
        list,
    ))
}

// A held click must survive *every* intervening frame on the same row.
// No titles, request data or draft text are retained.
#[derive(Clone, Copy)]
struct Last {
    pass: u64,
    owner: Id,
    press: Option<(Id, Rect)>,
    focus: Option<Id>,
}

pub(super) fn single(i: &egui::InputState) -> bool {
    let (mut press, mut release, mut key, mut space) = (false, false, None, false);
    for ev in &i.raw.events {
        match ev {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed,
                modifiers,
                ..
            } if modifiers.is_none() && !release && (!*pressed || !press) => {
                if *pressed {
                    press = true;
                } else {
                    release = true;
                }
            }
            Event::Key {
                key: k @ (Key::Enter | Key::Space),
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if key.is_none() && modifiers.is_none() => key = Some(*k),
            Event::Text(t) if !space && t == " " => space = true,
            Event::PointerMoved(_) | Event::MouseMoved(_) | Event::Key { pressed: false, .. } => {}
            _ => return false,
        }
    }
    i.focused
        && i.modifiers.is_none()
        && i.raw.dropped_files.is_empty()
        && (!space || key == Some(Key::Space))
        && (key.is_none() || (!press && !release && !i.pointer.any_down()))
}

pub(super) fn started_on(i: &egui::InputState, rect: Rect) -> bool {
    i.raw.events.iter().any(|e| match e {
        Event::PointerButton {
            pos,
            pressed: true,
            button: PointerButton::Primary,
            ..
        } => rect.contains(*pos),
        _ => false,
    })
}

fn pick(ui: &mut Ui, owner: Id, list: &[&Value]) -> Option<String> {
    let slot = Id::new(("fork-press", ui.ctx().viewport_id()));
    let pass = ui.ctx().cumulative_pass_nr();
    let previous = ui
        .data(|d| d.get_temp::<Last>(slot))
        .filter(|old| old.pass.checked_add(1) == Some(pass) && old.owner == owner);
    let mut next = Last {
        pass,
        owner,
        press: None,
        focus: None,
    };
    let valid = previous.is_some() && ui.input(single) && ui.is_enabled() && !ui.should_close();
    let bounds = ui.ctx().content_rect();
    ui.set_width((bounds.width() * 0.4).clamp(120., 280.));
    let mut choice = None;
    egui::ScrollArea::vertical()
        .max_height((bounds.height() * 0.55).min(300.))
        .show(ui, |ui| {
            for (index, row) in list.iter().enumerate() {
                let id = s(row, "id");
                // Repeated forks often have identical titles; the ordinal is
                // display-only. Neither an index nor a label is a destination.
                let label = format!("{}. {}", index + 1, title_of(row));
                let r = ui
                    .push_id((owner, id), |ui| {
                        ui.add(egui::Button::new(label).truncate())
                    })
                    .inner;
                if !r.enabled() || !r.interact_rect.contains(r.rect.center()) {
                    continue;
                }
                if r.has_focus() {
                    next.focus = Some(r.id);
                }
                if !valid {
                    continue;
                }
                let held = (r.id, r.rect);
                let prior = previous.is_some_and(|old| old.press == Some(held));
                let down = ui.input(|i| started_on(i, r.interact_rect));
                if r.is_pointer_button_down_on() && (down || prior) {
                    next.press = Some(held);
                }
                if r.clicked()
                    && if r.clicked_by(PointerButton::Primary) {
                        (prior || down)
                            && r.interact_pointer_pos()
                                .is_some_and(|p| r.interact_rect.contains(p))
                    } else {
                        r.has_focus() && previous.is_some_and(|old| old.focus == Some(r.id))
                    }
                {
                    choice = Some(id.to_owned());
                }
            }
        });
    ui.data_mut(|d| d.insert_temp(slot, next));
    choice
}

pub(super) fn menu(app: &mut App, ui: &mut Ui) {
    let Some((owner, list)) = available(app, ui).filter(|_| !ui.should_close()) else {
        // Keep the next title-menu item's auto ID stable as forks come and go.
        ui.skip_ahead_auto_ids(1);
        return;
    };
    let title = message!("Forks ({})", "분기 대화 {}개", list.len());
    let target = ui
        .push_id(owner, |ui| {
            ui.menu_button(title, |ui| pick(ui, owner, &list))
                .inner
                .flatten()
        })
        .inner;
    if let Some(id) = target
        && available(app, ui)
            .is_some_and(|(latest, rows)| latest == owner && rows.iter().any(|r| r["id"] == id))
    {
        ui.close();
        app.switch(app.project.clone(), id);
    }
}
