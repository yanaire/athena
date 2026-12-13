//! Fork-style permission radio strip. It only consumes the modes exposed
//! by this provider; a missing or empty list never expands to all modes.
use super::*;
use crate::{commands::PermissionAnchor, locale::tr, settings::Policy};
use egui::{Id, Key, Modifiers, Popup, Response, Sense, WidgetInfo, WidgetType};
mod input;
const MODES: [&str; 4] = [
    "approval-required",
    "auto-accept-edits",
    "auto",
    "full-access",
];

fn description(mode: &str) -> &'static str {
    match mode {
        "approval-required" => tr(
            "Ask before commands and file changes.",
            "명령 실행과 파일 변경 전에 물어봅니다.",
        ),
        "auto-accept-edits" => tr(
            "Auto-approve edits, ask before other actions.",
            "파일 편집은 자동으로 승인하고 다른 작업은 먼저 물어봅니다.",
        ),
        "auto" => tr(
            "Supported providers approve routine actions; others still ask.",
            "지원하는 제공자만 일상적인 작업을 자동으로 승인합니다.",
        ),
        "full-access" => tr(
            "Allow commands and edits without prompts.",
            "확인 없이 명령 실행과 파일 편집을 허용합니다.",
        ),
        _ => tr("Permissions are unavailable.", "권한을 확인할 수 없습니다."),
    }
}

#[derive(Clone, Copy, Hash)]
struct Choice {
    mode: &'static str,
    denial: Option<&'static str>,
}

fn choices(
    config: &Value,
    instance: &str,
    ready: bool,
    blocked: impl Fn(&str) -> Option<&'static str>,
) -> Vec<Choice> {
    let mut entries = rows(config, "providers")
        .iter()
        .filter(|p| p["instanceId"] == instance);
    let Some(provider) = entries.next() else {
        return Vec::new();
    };
    if instance.is_empty() || entries.next().is_some() {
        return Vec::new();
    }
    let modes = rows(provider, "supportedRuntimeModes");
    let policy = Policy::from_config(config);
    let valid = modes
        .iter()
        .all(|m| m.as_str().is_some_and(|v| MODES.contains(&v)));
    MODES
        .into_iter()
        .filter(|mode| modes.iter().any(|m| m == *mode))
        .map(|mode| {
            let denial = if policy.mode_denied(mode) {
                Some(tr(
                    "This mode is restricted by your organization.",
                    "조직 정책에서 제한한 모드입니다.",
                ))
            } else if let Some(text) = blocked(mode) {
                Some(text)
            } else if !ready || !valid || modes.iter().filter(|m| **m == mode).count() != 1 {
                Some(tr(
                    "Permissions are unavailable.",
                    "권한을 확인할 수 없습니다.",
                ))
            } else {
                None
            };
            Choice { mode, denial }
        })
        .collect()
}

struct Menu {
    current: String,
    items: Vec<Choice>,
    owner: Id,
}

impl App {
    fn permission_menu(&self) -> Menu {
        let scope = self.permission_owner_id();
        let ready = scope.is_some();
        let items = choices(&self.config, &self.provider, ready, |m| {
            self.settings.accounts.blocked(m)
        });
        let owner = Id::new((
            ("permissions", scope),
            self.generation,
            &self.project,
            &self.thread,
            &self.provider,
            &self.model,
            &self.runtime,
            self.jobs.provider_clock(),
            &items,
            s(&self.config["environment"], "environmentId"),
            s(&self.detail["thread"], "worktreePath"),
        ));
        Menu {
            current: self.runtime.clone(),
            items,
            owner,
        }
    }

    pub(crate) fn can_choose_permission(&self, mode: &str) -> bool {
        self.permission_menu_ready()
            && self
                .permission_menu()
                .items
                .iter()
                .any(|c| c.mode == mode && c.denial.is_none())
    }

    pub(super) fn permission_section(&mut self, ui: &mut Ui) {
        let menu = self.permission_menu();
        if let Some(mode) = menu.strip(ui, false, false) {
            self.request_mode(mode);
            ui.close();
        }
    }

    pub(super) fn permission_popup(&mut self, trigger: &Response, anchor: PermissionAnchor) {
        let requested = self.take_permission_menu_request(&trigger.ctx, anchor);
        if !trigger.enabled()
            || (!requested && !trigger.clicked() && !Popup::is_any_open(&trigger.ctx))
        {
            return;
        }
        self.permission_menu()
            .popup(trigger, anchor, requested, |mode| self.request_mode(mode));
    }

    // This is a second pointer target, not a second consumer of composer.mode.
    // New-thread context and overflow keep their existing shortcut ownership.
    pub(super) fn permission_chip(&mut self, ui: &mut Ui) {
        let color = if self.runtime == "full-access" {
            error_color()
        } else {
            muted()
        };
        if self.fresh_composer
            || !ui.is_enabled()
            || self.outputs_sheet_layout(ui.ctx())
            || ui.memory(|m| m.top_modal_layer().is_some())
        {
            chip(ui, mode_label(&self.runtime), color);
            return;
        }
        self.permission_menu()
            .chip(ui, color, |mode| self.request_mode(mode));
    }

    pub(super) fn render_permission_sync(&mut self, ui: &mut Ui) {
        if !self.permission_pending() {
            return;
        }
        if self.pending_sync || self.jobs.busy(Job::Thread) || self.jobs.busy(Job::ApplyPermission)
        {
            caption(ui, tr("Checking permissions…", "권한 확인 중…"));
        } else if ui
            .button(tr("Refresh permissions", "권한 다시 확인"))
            .clicked()
        {
            self.pending_sync = true;
            ui.ctx().request_repaint();
        }
    }
}

impl Menu {
    fn chip(&self, ui: &mut Ui, color: egui::Color32, choose: impl FnOnce(&'static str)) {
        let label = mode_label(&self.current);
        if !self.items.iter().any(|item| item.denial.is_none()) {
            chip(ui, label, color);
            return;
        }
        // Match theme::chip's frame, including both automatic allocations, so
        // the sender, plan and model controls do not move or inherit a click.
        let rect = Frame::new()
            .fill(color.gamma_multiply(0.09))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(7, 3))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(label).size(12.).color(color)).selectable(false),
                );
            })
            .response
            .rect;
        // Omit the target during IME or window transitions. egui then drops
        // a pending press, even when the interruption ends before release.
        if !ui.clip_rect().contains_rect(rect)
            || ui.input(|i| {
                !i.focused
                    || i.raw
                        .events
                        .iter()
                        .any(|e| matches!(e, egui::Event::Ime(_) | egui::Event::WindowFocused(_)))
            })
        {
            return;
        }
        // In particular, ⋯ can turn into Queue between press and release.
        let bounds = [rect.left(), rect.top(), rect.right(), rect.bottom()].map(f32::to_bits);
        let id = ui.make_persistent_id(("permission-chip", self.owner, label, bounds));
        let trigger = ui.interact(rect, id, Sense::click());
        let hint = crate::locale::message!("Permissions: {label}", "권한: {label}");
        trigger.widget_info(|| WidgetInfo::labeled(WidgetType::Button, trigger.enabled(), &hint));
        if trigger.hovered() || trigger.has_focus() {
            ui.painter().rect_stroke(
                rect,
                6.,
                Stroke::new(1_f32, color),
                egui::StrokeKind::Inside,
            );
        }
        let trigger = trigger
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(hint);
        let current = Popup::is_id_open(ui.ctx(), id.with(self.owner));
        let requested = !Popup::is_any_open(ui.ctx())
            && trigger.clicked()
            && explicit(ui, &trigger)
            && super::copy_button::single_action(ui)
            && ui.input(|i| i.modifiers.is_none());
        if current || requested {
            // Like the queue shortcut, only an explicit open requests focus.
            self.popup(&trigger, PermissionAnchor::Queue, requested, choose);
        }
    }

    fn popup(
        &self,
        trigger: &Response,
        anchor: PermissionAnchor,
        requested: bool,
        choose: impl FnOnce(&'static str),
    ) {
        let id = trigger.id.with(self.owner);
        let mut popup = Popup::menu(trigger).id(id);
        if matches!(anchor, PermissionAnchor::Queue) {
            // Ordinary clicks open the existing overflow menu; the
            // shortcut opens its permission section alone at this trigger.
            popup = popup.open_memory(None);
        }
        if requested {
            Popup::open_id(&trigger.ctx, id);
        }
        let focus_ticket = id.with("focus-next-paint");
        let pass = trigger.ctx.cumulative_pass_nr();
        if requested {
            trigger.ctx.data_mut(|d| d.insert_temp(focus_ticket, pass));
        }
        let align = match anchor {
            PermissionAnchor::Queue => egui::RectAlign::TOP_START,
            PermissionAnchor::Context => egui::RectAlign::TOP_END,
        };
        popup
            .align(align)
            .layout(Layout::top_down(Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                // A first egui Area sizing pass can't focus disabled
                // descendants. Retain only this gesture for its first paint.
                let opening = ui
                    .data(|d| d.get_temp::<u64>(focus_ticket))
                    .is_some_and(|start| pass.saturating_sub(start) <= 2);
                // A reused chip area skips the initial sizing pass. The
                // opening pointer release can still clear radio focus at
                // the end of that pass. Hand off on the next paint, just
                // as on first open, without accepting the opening click.
                let chip_click = matches!(anchor, PermissionAnchor::Queue)
                    && requested
                    && trigger.clicked_by(egui::PointerButton::Primary);
                if !ui.is_sizing_pass() && ui.is_enabled() && !chip_click {
                    ui.data_mut(|d| d.remove::<u64>(focus_ticket));
                }
                if let Some(mode) = self.strip(ui, opening, true) {
                    choose(mode);
                    ui.close();
                }
            });
    }

    fn strip(&self, ui: &mut Ui, opening: bool, standalone: bool) -> Option<&'static str> {
        let width = (ui.ctx().content_rect().width() - 44.).clamp(120., 272.);
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 5.;
        ui.label(
            RichText::new(tr("Permissions", "권한"))
                .color(muted())
                .size(12.),
        );
        if self.items.is_empty() {
            caption(ui, description(""));
            return None;
        }
        let selected = self.items.iter().position(|c| c.mode == self.current);
        let ids: Vec<_> = self
            .items
            .iter()
            .map(|c| ui.make_persistent_id((self.owner, c.mode)))
            .collect();
        input::remember(ui, self.owner, standalone, &ids);
        let focus = ui.memory(|m| ids.iter().position(|id| m.has_focus(*id)));
        let desired = if opening {
            selected
                .filter(|&i| self.items[i].denial.is_none())
                .or_else(|| self.items.iter().position(|c| c.denial.is_none()))
        } else {
            focus.and_then(|i| arrow(ui, i, &self.items))
        };
        let (_, rail) = ui.allocate_space(vec2(width, 28.));
        ui.painter().rect_filled(rail, 7., pale());
        let area = rail.shrink(2.);
        let stride = area.width() / self.items.len() as f32;
        let mut preview = None;
        let mut choice = None;
        for (i, (cell, &id)) in self.items.iter().zip(&ids).enumerate() {
            let target = egui::Rect::from_min_size(
                area.min + vec2(stride * i as f32, 0.),
                vec2(stride, area.height()),
            );
            let enabled = cell.denial.is_none() && ui.is_enabled();
            let r = ui.interact(
                target,
                id,
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let checked = Some(i) == selected;
            let hovered = r.contains_pointer();
            r.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::RadioButton,
                    enabled,
                    checked,
                    mode_label(cell.mode),
                )
            });
            if enabled && desired == Some(i) {
                r.request_focus();
            }
            if enabled && r.has_focus() {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            ..Default::default()
                        },
                    )
                });
            }
            if checked || hovered {
                ui.painter().rect_filled(
                    target,
                    5.,
                    if checked { surface() } else { hover_fill() },
                );
            }
            if r.has_focus() {
                ui.painter().rect_stroke(
                    target,
                    5.,
                    Stroke::new(1_f32, accent()),
                    egui::StrokeKind::Inside,
                );
            }
            if hovered {
                preview = Some(i);
            }
            let color = if enabled {
                if checked { ink() } else { muted() }
            } else {
                muted().gamma_multiply(0.55)
            };
            home::intro::context::permission_glyph(ui.painter(), target.center(), cell.mode, color);
            if !opening && enabled && r.clicked() && explicit(ui, &r) {
                choice = Some(cell.mode);
            }
            if enabled {
                r.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
        let shown = preview
            .or(desired)
            .or(focus)
            .or(selected)
            .and_then(|i| self.items.get(i));
        let mode = shown.map_or("", |c| c.mode);
        let label = RichText::new(mode_label(mode))
            .size(14.)
            .color(if mode == self.current { ink() } else { muted() });
        ui.label(label);
        let details = shown
            .and_then(|c| c.denial)
            .unwrap_or_else(|| description(mode));
        let top = ui.cursor().min.y;
        ui.add(egui::Label::new(RichText::new(details).color(muted()).size(12.)).wrap());
        let extra = top + 32. - ui.min_rect().max.y;
        if extra > 0. {
            ui.add_space(extra);
        }
        choice
    }
}

fn arrow(ui: &Ui, index: usize, items: &[Choice]) -> Option<usize> {
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            (index + 1..items.len()).find(|n| items[*n].denial.is_none())
        } else if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            (0..index).rev().find(|n| items[*n].denial.is_none())
        } else {
            None
        }
    })
}

fn explicit(ui: &Ui, r: &Response) -> bool {
    // Response::clicked_by and focus helpers access Context too. Read them
    // before taking the input guard, including on pointer-only frames.
    let primary = r.clicked_by(egui::PointerButton::Primary);
    let focused = r.has_focus() && !r.gained_focus();
    ui.input(|input| {
        if input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Ime(_)))
        {
            return false;
        }
        primary
            || (focused
                && input.events.iter().any(|event| {
                    matches!(event,egui::Event::Key {
                key:Key::Enter|Key::Space,pressed:true,repeat:false,modifiers,..
            } if modifiers.is_none())
                }))
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod chip_tests;
