//! Pin and archive are separate one-shot commands. Never infer an action
//! from a missing projection or re-target a stale palette choice.
use super::*;
use egui::Id;

#[derive(Default)]
struct Choices {
    pin: Option<Id>,
    archive: Option<Id>,
}

fn stamp(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| !s.trim().is_empty())
}

// Both switches default to false in the original client. There is no
// confirmation dialog on this path: never treat a required check as granted.
fn no_prompt(settings: &Value, preferences: &Value, field: &str) -> bool {
    [settings, preferences]
        .iter()
        .all(|v| v.get(field).is_none_or(|flag| flag == false))
}

fn selected(app: &App) -> Option<&Value> {
    if !app.archived {
        let target = app.command_target()?;
        app.settings.ready_checkout(&target)?;
        return Some(target.row);
    }
    // The editor rightly refuses archived rows. Only the dedicated
    // archive list can provide a candidate for a restore.
    if !app.settings.thread_snapshot_ready() || app.thread.trim().is_empty() {
        return None;
    }
    let mut rows = rows(&app.shell, "threads")
        .iter()
        .filter(|t| t["id"] == app.thread);
    let row = rows.next()?;
    let target = crate::app::ThreadTarget {
        env: s(&app.config["environment"], "environmentId"),
        project: &app.project,
        thread: &app.thread,
        generation: app.generation,
        shell: &app.shell,
        detail: &app.detail,
        row,
    };
    target.resolve_project()?;
    let t = &app.detail["thread"];
    if rows.next().is_some()
        || t["id"] != app.thread
        || row["projectId"] != app.project
        || t["projectId"] != app.project
        || !app.detail["archivedAt"].is_null()
        || [row, t, &app.detail].iter().any(|r| {
            !r["deletedAt"].is_null() || r.get("environmentId").is_some_and(|id| id != target.env)
        })
        || !row["archivedAt"].is_string()
        || !stamp(&row["worktreePath"])
    {
        return None;
    }
    Some(row)
}

fn choices(app: &App, ctx: &Context, palette: bool) -> Option<Choices> {
    current_choices(app, settle::scope(app, ctx, palette)?)
}

fn current_choices(app: &App, scope: Id) -> Option<Choices> {
    let row = selected(app)?;
    let t = &app.detail["thread"];
    if !matches!(row.get("archivedAt"), Some(v) if stamp(v))
        || row.get("archivedAt") != t.get("archivedAt")
        || !stamp(&row["pinnedAt"])
        || !stamp(&row["activeRunId"])
        || s(t, "updatedAt").trim().is_empty()
        || row["providerInstanceId"] != app.provider
        || row["modelSelection"]["instanceId"] != app.provider
        || row["modelSelection"]["model"] != app.model
        || app.model.trim().is_empty()
        || row["runtimeMode"] != app.runtime
        || [
            "archivedAt",
            "pinnedAt",
            "updatedAt",
            "worktreePath",
            "modelSelection",
            "providerInstanceId",
            "runtimeMode",
            "settledOverride",
            "snoozedUntil",
        ]
        .iter()
        .any(|k| row[*k] != t[*k])
        || [row, t]
            .iter()
            .any(|r| !r["guestShare"].is_null() || !r["handoff"].is_null())
        || crate::chat::prompt_pending(row, &app.detail)
    {
        return None;
    }
    let runs = app.detail["runs"].as_array()?;
    let active = runs.iter().rev().find(|r| {
        matches!(
            r["status"].as_str(),
            Some("preparing" | "starting" | "running" | "waiting")
        )
    });
    let latest = active.or_else(|| runs.last());
    if latest.is_some_and(|r| s(r, "id").trim().is_empty() || s(r, "status").trim().is_empty())
        || row.get("activeRunId") != Some(active.map_or(&Value::Null, |r| &r["id"]))
        || row.get("latestRunId") != Some(latest.map_or(&Value::Null, |r| &r["id"]))
        || row["status"] != latest.map_or("idle", |r| s(r, "status"))
        || row["latestRunCompletedAt"] != *latest.map_or(&Value::Null, |r| &r["completedAt"])
    {
        return None;
    }
    let allowed = |key| no_prompt(&app.config["settings"], &app.saved["preferences"], key);
    let mark = |action: &'static str| {
        Id::new((
            scope,
            action,
            app.archived,
            row["archivedAt"].as_str(),
            row["pinnedAt"].as_str(),
            row["activeRunId"].as_str(),
            row["snoozedUntil"].as_str(),
            row["status"].as_str(),
            row["latestRunCompletedAt"].as_str(),
        ))
    };
    let pin = if app.archived || app.config["environment"]["capabilities"]["threadPinning"] != true
    {
        None
    } else if row["pinnedAt"].is_null() {
        Some(mark("thread.pin"))
    } else {
        allowed("confirmThreadUnpin").then(|| mark("thread.unpin"))
    };
    let archive = if active.is_some()
        || runs.iter().any(|r| !r["completedAt"].is_string())
        || app.tools.dirty()
    {
        None
    } else if app.archived {
        Some(mark("thread.unarchive"))
    } else {
        allowed("confirmThreadArchive").then(|| mark("thread.archive"))
    };
    Some(Choices { pin, archive })
}

pub(super) fn observe(app: &mut App, ctx: &Context) -> (Option<Id>, Option<Id>) {
    let palette = app.commands.palette;
    let current = choices(app, ctx, palette).unwrap_or_default();
    (
        app.commands.pin.observe(ctx, palette, current.pin),
        app.commands.archive.observe(ctx, palette, current.archive),
    )
}

pub(super) fn claim(app: &mut App, ctx: &Context, command: &str) -> bool {
    let intent = match command {
        "thread.pin" => app.commands.pin.consume(ctx),
        "thread.archive" => app.commands.archive.consume(ctx),
        _ => return false,
    };
    let Some((id, palette)) = intent else {
        return false;
    };
    let Some(current) = choices(app, ctx, palette) else {
        return false;
    };
    let owner = if command == "thread.pin" {
        current.pin
    } else {
        current.archive
    };
    owner == Some(id)
}

// Only the title menu whose button opened this visit may issue a choice.
// Keep pointer-down state separate from the command palette and shortcuts.
fn title_button(
    ui: &mut Ui,
    title: &egui::Response,
    slot: &'static str,
    action: &'static str,
    label: &'static str,
    owner: Option<Id>,
) -> bool {
    let key = Id::new(("title-thread-action", ui.ctx().viewport_id(), slot));
    let mut guard = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<settle::Guard>(key))
        .unwrap_or_default();
    let owner = owner.map(|id| id.with((title.id, action)));
    guard.observe(ui.ctx(), true, owner);
    if title.clicked() {
        guard.open_palette();
    }
    // A title regeneration notice or another optional menu entry can take
    // the previous button's auto ID while the pointer or focus is on it.
    let r = ui
        .push_id((title.id, action), |ui| {
            ui.add_enabled(guard.listed(), egui::Button::new(label))
        })
        .inner;
    let clicked = r.clicked()
        && r.interact_pointer_pos()
            .is_none_or(|p| r.interact_rect.contains(p));
    let selected = guard.title_pick(&r, clicked)
        && guard
            .consume(ui.ctx())
            .is_some_and(|(id, _)| owner == Some(id));
    ui.ctx().data_mut(|d| d.insert_temp(key, guard));
    selected
}

impl App {
    pub(crate) fn title_thread_action(
        &self,
        ui: &mut Ui,
        title: &egui::Response,
    ) -> Option<&'static str> {
        let popup = egui::Popup::default_response_id(title);
        let current = |ui: &Ui| {
            let scope = settle::title_scope(self, ui.ctx(), popup)?;
            current_choices(self, scope)
        };
        let choices = current(ui).unwrap_or_default();
        let (pin, pin_label) = if self.detail["thread"]["pinnedAt"].is_string() {
            ("thread.unpin", tr("Unpin thread", "고정 해제"))
        } else {
            ("thread.pin", tr("Pin thread", "대화 고정"))
        };
        let (archive, archive_label) = if self.detail["thread"]["archivedAt"].is_string() {
            (
                "thread.unarchive",
                tr("Unarchive thread", "보관함에서 꺼내기"),
            )
        } else {
            ("thread.archive", tr("Archive thread", "보관함으로 이동"))
        };
        let p = title_button(ui, title, "pin", pin, pin_label, choices.pin);
        let a = title_button(
            ui,
            title,
            "archive",
            archive,
            archive_label,
            choices.archive,
        );
        if p == a
            || ui.should_close()
            || ui.layer_id().id != popup
            || !egui::containers::menu::MenuState::is_deepest_open_sub_menu(ui.ctx(), popup)
        {
            return None;
        }
        let verified = current(ui)?;
        if p && verified.pin == choices.pin {
            Some(pin)
        } else if a && verified.archive == choices.archive {
            Some(archive)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_and_archive_never_bypass_a_required_confirmation() {
        for key in ["confirmThreadArchive", "confirmThreadUnpin"] {
            assert!(no_prompt(&json!({}), &json!({key:false}), key));
            for v in [json!(true), json!(null), json!("false"), json!(1)] {
                assert!(!no_prompt(&json!({key:v}), &json!({}), key));
                assert!(!no_prompt(&json!({key:false}), &json!({key:v}), key));
            }
        }
    }

    #[test]
    fn title_menu_does_not_retarget_a_held_press() {
        use egui::{CentralPanel, Event, PointerButton, Pos2, RawInput, vec2};
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for change in ["same", "direction", "visit", "notice", "cancel"] {
            let ctx = Context::default();
            let frame = |events, change: &str| {
                let mut anchor = Pos2::ZERO;
                let mut target = Pos2::ZERO;
                let mut picked = false;
                let _ = ctx.run(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            let title = ui.button("Menu");
                            anchor = title.rect.center();
                            egui::Popup::menu(&title).show(|ui| {
                                if change == "notice" {
                                    ui.label("Notice");
                                }
                                target = ui.next_widget_position() + vec2(6., 6.);
                                let kind = if change == "direction" {
                                    "thread.unpin"
                                } else {
                                    "thread.pin"
                                };
                                let owner = Id::new(change == "visit");
                                picked |= title_button(ui, &title, "pin", kind, "Pin", Some(owner));
                            });
                        });
                    },
                );
                (anchor, target, picked)
            };
            let (title, _, _) = frame(vec![], "same");
            frame(
                vec![
                    Event::PointerMoved(title),
                    button(title, true),
                    button(title, false),
                ],
                "same",
            );
            frame(vec![], "same");
            let (_, pin, _) = frame(vec![], "same");
            assert_ne!(pin, Pos2::ZERO);
            frame(vec![Event::PointerMoved(pin), button(pin, true)], "same");
            let mut release = vec![button(pin, false)];
            if change == "cancel" {
                release.push(Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            let (_, _, picked) = frame(release, change);
            assert_eq!(picked, change == "same", "{change}");
        }
    }
}
