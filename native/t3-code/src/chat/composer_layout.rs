//! Desktop lane geometry and the composer action rail. The existing model,
//! permission, dispatch and voice handlers stay authoritative.
use super::*;
use egui::{Color32, Rect};

pub(super) fn frame(dark: bool) -> Frame {
    Frame::new()
        .fill(surface())
        .corner_radius(16)
        .inner_margin(Margin {
            left: 7,
            right: 7,
            top: 13,
            bottom: 7,
        })
        .stroke(Stroke::new(
            1_f32,
            if dark {
                border()
            } else {
                Color32::from_gray(235)
            },
        ))
        .shadow(egui::epaint::Shadow {
            offset: [0, 1],
            blur: 3,
            spread: 0,
            color: Color32::from_black_alpha(14),
        })
}

// Local workspaces without a repository have no branch rail in T3. Keep
// the picker in the options menu; never hide a setup in progress, guest
// request, or workspace change just because a refresh has not finished.
fn needs_footer(git: &Value, detail: &Value, worktree: bool) -> bool {
    worktree
        || !s(git, "refName").is_empty()
        || !rows(&git["workingTree"], "files").is_empty()
        || detail["thread"]["guestShare"].is_object()
        || detail["thread"]["worktreePath"].is_string()
        || rows(detail, "runs").last().is_some_and(|run| {
            run["status"] == "running" && run["workspacePreparation"]["type"] == "worktree"
        })
}

pub(super) fn footer(app: &mut App, ui: &mut Ui, rect: Rect) -> f32 {
    if !needs_footer(&app.git, &app.detail, app.worktree_strategy().is_some()) {
        return rect.bottom() - 20.;
    }
    let footer = Rect::from_min_size(
        egui::pos2(rect.left(), rect.bottom() - 41.),
        vec2(rect.width(), 28.),
    );
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(footer)
            .layout(Layout::left_to_right(Align::Center)),
    );
    app.workspace_button(&mut bar);
    if changes_clicked(&mut bar, &app.git) {
        app.toggle_panel(Panel::Diff);
    }
    app.guest_badge(&mut bar);
    footer.top() - 6.
}

pub(super) fn changes_clicked(ui: &mut Ui, git: &Value) -> bool {
    let count = rows(&git["workingTree"], "files").len();
    count != 0
        && ui
            .push_id("working-tree-changes", |ui| {
                ui.link(crate::locale::message!(
                    "Changes: {count}",
                    "변경 {count}개"
                ))
                .clicked()
            })
            .inner
}

// Light default blue mirrors the fork's compact blueprint at 64% opacity.
// Paint on the parent layer so egui doesn't fade the disabled artwork twice.
fn idle_blueprint(p: &egui::Painter, rect: Rect) {
    let center = rect.center();
    let mut path = egui::epaint::tessellator::Path::default();
    path.add_circle(center, rect.width() / 2.);
    let mut disk = egui::Mesh::default();
    path.fill(1. / p.pixels_per_point(), Color32::WHITE, &mut disk);
    let low = Color32::from_rgb(16, 64, 212);
    let high = Color32::from_rgb(72, 160, 255);
    for v in &mut disk.vertices {
        let t = (v.pos - rect.min).dot(vec2(1., 0.6)) / (1.6 * rect.width());
        v.color = low
            .lerp_to_gamma(high, t)
            .gamma_multiply(0.64 * f32::from(v.color.a()) / 255.);
    }
    p.add(egui::Shape::mesh(disk));
    let pen = Stroke::new(1.8_f32, Color32::WHITE);
    let tip = center - vec2(0., 4.5);
    p.line_segment([tip, center + vec2(0., 4.5)], pen);
    for x in [-4., 4.] {
        p.line_segment([tip, tip + vec2(x, 4.)], pen);
    }
}

fn submit(ui: &mut Ui, enabled: bool, hint: &str) -> bool {
    let blueprint = (!enabled
        && ui.is_enabled()
        && !ui.visuals().dark_mode
        && accent_color() == Color32::from_rgb(61, 91, 203))
    .then(|| ui.painter().clone());
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            let (rect, r) = ui.allocate_exact_size(vec2(32., 32.), egui::Sense::click());
            if let Some(p) = &blueprint {
                idle_blueprint(p, rect);
            } else {
                let fill = if enabled {
                    accent_color()
                } else {
                    Color32::from_rgb(93, 147, 250)
                };
                ui.painter().circle_filled(rect.center(), 16., fill);
                icon(ui, rect.center(), Icon::Send, Color32::WHITE);
            }
            if r.has_focus() || r.hovered() {
                ui.painter()
                    .circle_stroke(rect.center(), 15., Stroke::new(1_f32, ink()));
            }
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint));
            r.on_hover_text(hint).on_disabled_hover_text(hint)
        })
        .inner;
    enabled && response.clicked()
}

// Held queued messages keep the queue and its delivery mode active but
// have no work to stop. Do not hide a held preparation or a live child.
fn show_task_stop(detail: &Value, running: bool) -> bool {
    (running
        && rows(detail, "runs").iter().any(|run| {
            run["completedAt"].is_null() && (run["status"] != "queued" || run["queueHeld"] != true)
        }))
        || rows(detail, "subagents")
            .iter()
            .any(|child| child["completedAt"].is_null())
}

pub(super) fn rail(app: &mut App, ui: &mut Ui, running: bool, shortcut: bool) -> bool {
    let stopping = show_task_stop(&app.detail, running);
    let custom = app.runtime != "approval-required"
        || app.plan
        || !s(&app.options, "reasoningEffort").is_empty();
    let narrow = ui.available_width()
        < if stopping || custom || running || app.queue.fresh {
            410.
        } else if app.tools.inline_outputs(ui.ctx(), app.commands.maximized) {
            230.
        } else {
            304.
        };
    let mut send = false;
    let left = |app: &mut App, ui: &mut Ui| {
        if button(ui, Icon::Paperclip, "", false)
            .on_hover_text(crate::locale::tr("Attach file", "파일 첨부"))
            .clicked()
            && !app.jobs.busy(Job::Attachment)
            && let Some(file) = rfd::FileDialog::new().pick_file()
        {
            app.load(Job::Attachment, "", json!(file));
        }
        app.dispatch_options(ui, running);
        if app.runtime != "approval-required" {
            chip(
                ui,
                mode_label(&app.runtime),
                if app.runtime == "full-access" {
                    error_color()
                } else {
                    muted()
                },
            );
        }
        if app.plan {
            chip(ui, crate::locale::tr("Plan", "계획"), accent());
        }
        if !s(&app.options, "reasoningEffort").is_empty() {
            app.model_options(ui);
        }
    };
    if narrow {
        ui.horizontal_wrapped(|ui| left(app, ui));
    }
    ui.horizontal(|ui| {
        ui.set_height(32.);
        ui.spacing_mut().item_spacing.x = 4.;
        if !narrow {
            left(app, ui);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let enabled = app.can_send_draft();
            let hint = if app
                .settings
                .prefs
                .send_shortcut
                .requires_modifier(&app.draft.text)
            {
                crate::locale::message!("{} to send", "{} 전송", crate::settings::MOD_ENTER)
            } else {
                crate::locale::tr("Enter to send", "Enter 전송").to_owned()
            };
            send = (submit(ui, enabled, &hint) || shortcut) && enabled;
            app.voice_button(ui);
            if stopping
                && button(ui, Icon::Stop, "", true)
                    .on_hover_text(crate::locale::tr("Stop task", "작업 중지"))
                    .clicked()
            {
                app.command(Job::Mutate, json!({"type":"thread.stop"}));
            }
            app.models(ui);
        });
    });
    send
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, PointerButton, RawInput};
    #[test]
    fn held_queue_alone_is_not_a_stop_target() {
        let mut detail = json!({
            "runs": [
                {"status":"completed","completedAt":"done"},
                {"status":"queued","queueHeld":true,"completedAt":null},
                {"status":"queued","queueHeld":true,"completedAt":null}
            ],
            "subagents":[{"completedAt":"done"}]
        });
        assert!(!show_task_stop(&detail, true));
        detail["runtimeRequests"] = json!([{"status":"pending"}]);
        assert!(!show_task_stop(&detail, true));
        for status in ["preparing", "starting", "running", "waiting"] {
            detail["runs"][1]["status"] = json!(status);
            assert!(show_task_stop(&detail, true), "{status}");
        }
        detail["runs"][1]["status"] = json!("queued");
        for held in [json!(false), Value::Null] {
            detail["runs"][1]["queueHeld"] = held;
            assert!(show_task_stop(&detail, true));
        }
        detail["runs"][1]["queueHeld"] = json!(true);
        detail["subagents"][0]["completedAt"] = Value::Null;
        assert!(show_task_stop(&detail, true));
        detail["runs"] = json!([]);
        assert!(show_task_stop(&detail, false));
        assert!(!show_task_stop(&Value::Null, false));
    }

    #[test]
    fn reserve_footer_for_workspace_details_or_guest_state() {
        let empty = json!({});
        assert!(!needs_footer(&empty, &empty, false));
        assert!(needs_footer(&json!({"refName":"main"}), &empty, false));
        assert!(needs_footer(
            &json!({"workingTree":{"files":[{"path":"demo"}]}}),
            &empty,
            false
        ));
        for d in [
            json!({"thread":{"guestShare":{}}}),
            json!({"thread":{"worktreePath":"/demo"}}),
            json!({"runs":[{"status":"running","workspacePreparation":{"type":"worktree"}}]}),
        ] {
            assert!(needs_footer(&empty, &d, false));
        }
        assert!(needs_footer(&empty, &empty, true));
    }
    #[test]
    fn a_late_working_tree_shows_a_link_without_taking_the_editor_click() {
        let ctx = Context::default();
        let field = egui::Id::new("editor");
        let clean = Value::Null;
        let changed = json!({"workingTree":{"files":[{"path":"README.md"}]}});
        let mut text = String::new();
        let mut frame = |git: &Value, event: Option<Event>| {
            let mut hit = false;
            let mut link = None;
            let raw = RawInput {
                events: event.into_iter().collect(),
                ..Default::default()
            };
            let output = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .id(field)
                            .desired_rows(2),
                    );
                    ui.horizontal(|ui| {
                        hit = changes_clicked(ui, git);
                        link = ui.min_rect().is_positive().then(|| ui.min_rect().center());
                    });
                });
            });
            assert!(output.platform_output.commands.is_empty());
            (hit, link)
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(frame(&clean, None), (false, None));
        let at = ctx.read_response(field).unwrap().interact_rect.center();
        assert!(!frame(&changed, Some(Event::PointerMoved(at))).0);
        assert!(!frame(&changed, Some(pointer(at, true))).0);
        let (hit, link) = frame(&changed, Some(pointer(at, false)));
        assert!(!hit && ctx.memory(|m| m.has_focus(field)));
        assert_eq!(ctx.read_response(field).unwrap().interact_rect.center(), at);
        let link = link.unwrap();
        assert!(!frame(&changed, Some(Event::PointerMoved(link))).0);
        assert!(!frame(&changed, Some(pointer(link, true))).0);
        assert!(frame(&changed, Some(pointer(link, false))).0);
        assert_eq!(frame(&clean, None), (false, None));
    }

    #[test]
    fn click_requires_a_fresh_release_while_enabled() {
        let ctx = Context::default();
        let pos = egui::pos2(24., 24.);
        let frame = |enabled, pressed: Option<bool>| {
            let mut hit = false;
            let mut events = vec![Event::PointerMoved(pos)];
            if let Some(pressed) = pressed {
                events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        hit = submit(ui, enabled, "Send");
                    });
                },
            );
            hit
        };
        assert!(!frame(false, None));
        assert!(!frame(false, Some(true)));
        assert!(!frame(false, Some(false)));
        assert!(!frame(true, None));
        assert!(!frame(true, Some(true)));
        assert!(frame(true, Some(false)));
        assert!(!frame(true, None));
        assert!(!frame(true, Some(true)));
        assert!(!frame(false, Some(false)));
    }
}
