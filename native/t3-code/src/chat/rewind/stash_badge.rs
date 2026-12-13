//! The composer shoulder is a view of the existing stash, never the stash
//! shortcut (which may take the draft or pop the only entry).
use super::*;
use egui::{
    Align2, Context, FontId, Id, Key, Rect, Sense, StrokeKind, WidgetInfo, WidgetType, pos2,
};

const HEIGHT: f32 = 26.;

#[derive(Clone, Copy)]
struct Opened {
    owner: Id,
    pass: u64,
}
fn session() -> Id {
    Id::new("stash-opened-via-shoulder")
}
fn window() -> Id {
    Id::new("보관한 메시지")
}

impl App {
    fn stash_visit(&self) -> Option<Id> {
        if !self.stash_ready()
            || self.awaiting_composer_reply()
            || self.permission_pending()
            || self.commands.palette
            || self.commands.picker.open()
            || self.settings.visible
            || self.moving.is_some()
            || self.rename.is_some()
            || self.forge.open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.guest.dialog_open()
            || self.jobs.busy(Job::Create)
            || self.jobs.busy(Job::Access)
            || self.jobs.busy(Job::Setup)
            || self.jobs.busy(Job::Send)
            || self.jobs.busy(Job::ApplyPermission)
            || self.queue.has_local_input()
            || self.commands.find
            || self.tools.panel == Panel::Device
            || (self.tools.panel != Panel::None && self.commands.maximized)
            || [
                Job::Mutate,
                Job::Guest,
                Job::GrantFolder,
                Job::Rewind,
                Job::ModeLimits,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
        {
            return None;
        }
        let t = self.command_target()?;
        let project = self.settings.ready_checkout(&t)?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock)
            || [t.row, &t.detail["thread"]]
                .iter()
                .any(|r| !r["guestShare"].is_null() || !r["handoff"].is_null())
            || self.provider.is_empty()
        {
            return None;
        }
        Some(Id::new((
            "stash-visit",
            t.env,
            t.project,
            t.thread,
            t.generation,
            s(project, "workspaceRoot"),
            &t.row["worktreePath"],
            clock,
            &self.provider,
            &self.model,
        )))
    }

    // Keep the composer anchored. Only the message viewport gives up space.
    pub(in crate::chat) fn stash_shoulder(&mut self, ui: &mut Ui, space: &mut Rect) {
        let n = self.settings.prefs.stash.len();
        if n == 0 || n > MAX_ENTRIES || space.height() < HEIGHT + 88. {
            return;
        }
        let Some(owner) = self.stash_visit() else {
            return;
        };
        let active = !self.stash_open
            && !self.commands.ime_active()
            && !egui::Popup::is_any_open(ui.ctx())
            && self.permission_menu_ready();
        if let Some((rect, open)) = badge(ui, *space, owner, n, active) {
            space.set_bottom(rect.top() - 6.);
            if open && self.stash_visit() == Some(owner) && self.settings.prefs.stash.len() == n {
                let pass = ui.ctx().cumulative_pass_nr();
                ui.data_mut(|d| d.insert_temp(session(), Opened { owner, pass }));
                self.stash_open = true;
                self.focus = true;
            }
        }
    }

    // A stale or obscured visit cannot keep a newly opened drawer alive.
    // Other routes keep their own existing eligibility.
    pub(super) fn prepare_stash_drawer(&mut self, ctx: &Context) -> bool {
        if !self.stash_open {
            ctx.data_mut(|d| d.remove::<Opened>(session()));
            return false;
        }
        let pass = ctx.cumulative_pass_nr();
        let opened = ctx.data(|d| d.get_temp::<Opened>(session()));
        if let Some(previous) = opened {
            if self.stash_visit() != Some(previous.owner)
                || (previous.pass != pass && previous.pass.checked_add(1) != Some(pass))
            {
                self.stash_open = false;
                ctx.data_mut(|d| d.remove::<Opened>(session()));
                return false;
            }
            ctx.data_mut(|d| d.insert_temp(session(), Opened { pass, ..previous }));
        }
        let focus = ctx.memory(|m| m.focused());
        let allowed = focus.is_none_or(|id| {
            id == composer_id(&self.thread)
                || ctx
                    .read_response(id)
                    .is_some_and(|r| r.layer_id.id == window())
        });
        if allowed
            && !self.commands.ime_active()
            && !egui::Popup::is_any_open(ctx)
            && !self.composer_covered()
            && !self.commands.picker.open()
            && !self.commands.palette
            && !self.commands.find
            && !self.awaiting_composer_reply()
            && ctx.input(|i| {
                i.focused
                    && !i.pointer.any_down()
                    && i.modifiers.is_none()
                    && i.events
                        .iter()
                        .filter(|ev| matches!(ev, egui::Event::Key { pressed: true, .. }))
                        .count()
                        == 1
                    && i.events.iter().all(|ev| {
                        matches!(
                            ev,
                            egui::Event::Key {
                                key: Key::Escape,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                                ..
                            } | egui::Event::Key { pressed: false, .. }
                                | egui::Event::PointerMoved(_)
                                | egui::Event::MouseMoved(_)
                        )
                    })
            })
        {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
            self.stash_open = false;
            self.focus = true;
            ctx.data_mut(|d| d.remove::<Opened>(session()));
            return false;
        }
        // The activation that opened the drawer cannot also restore or delete.
        opened.is_none_or(|prev| prev.pass != pass)
    }
}

fn badge(ui: &Ui, space: Rect, owner: Id, n: usize, enabled: bool) -> Option<(Rect, bool)> {
    let label = message!("Stash {n}", "임시 저장함 {n}");
    let galley = ui
        .painter()
        .layout_no_wrap(label, FontId::proportional(13.), muted());
    let size = vec2((galley.size().x + 37.).ceil(), HEIGHT);
    let rect = Rect::from_min_size(
        pos2(space.right() - 12. - size.x, space.bottom() + 10. - HEIGHT),
        size,
    );
    if rect.left() < space.left()
        || galley.size().y > HEIGHT - 2.
        || !ui.clip_rect().contains_rect(rect)
    {
        return None;
    }
    let id = owner.with(("stash-count", n));
    let enabled = enabled && ui.is_enabled();
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = enabled && (response.hovered() || response.has_focus());
    let paint = ui.painter().with_clip_rect(rect);
    paint.rect(
        rect,
        egui::CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        },
        if hover { hover_fill() } else { surface() },
        Stroke::new(
            1_f32,
            if enabled && response.has_focus() {
                accent()
            } else {
                border()
            },
        ),
        StrokeKind::Inside,
    );
    let center = rect.left_center() + vec2(14., 0.);
    let offset = [
        (-4., 6.),
        (-4., -6.),
        (4., -6.),
        (4., 6.),
        (0., 3.),
        (-4., 6.),
    ];
    paint.add(egui::Shape::line(
        offset
            .into_iter()
            .map(|(x, y)| center + vec2(x, y))
            .collect(),
        Stroke::new(1.25_f32, muted()),
    ));
    let pos = Align2::LEFT_CENTER
        .anchor_size(rect.left_center() + vec2(26., 0.), galley.size())
        .min;
    paint.galley(pos, galley, muted());
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            enabled,
            message!(
                "Stashed prompts: {n}. Open stash.",
                "임시 저장한 프롬프트: {n}개. 임시 저장함 열기."
            ),
        )
    });
    let pass = ui.ctx().cumulative_pass_nr();
    let slot = ui.id().with("stash-activation");
    let (down, clean) = ui.input(|i| (i.pointer.any_down(), crate::markdown::code_gesture(i)));
    let valid = ui.data_mut(|d| {
        let same = d.get_temp::<(Id, Rect, u64, bool)>(slot).is_some_and(
            |(old, bounds, last, blocked)| {
                old == id && bounds == rect && last.checked_add(1) == Some(pass) && !blocked
            },
        );
        let accept = same && clean && enabled;
        d.insert_temp(slot, (id, rect, pass, !enabled || down && !accept));
        accept && !down
    });
    Some((
        rect,
        valid
            && response.clicked()
            && response
                .interact_pointer_pos()
                .is_none_or(|p| rect.contains(p)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};
    #[test]
    fn the_stash_count_is_an_explicit_single_activation_in_the_same_visit() {
        let ctx = Context::default();
        let rect = Rect::from_min_max(pos2(50., 40.), pos2(780., 420.));
        let frame = |id: u32, count: usize, enabled: bool, events: Vec<Event>| {
            let mut out = None;
            let result = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_max(pos2(0., 0.), pos2(840., 540.))),
                    events,
                    ..Default::default()
                },
                |c| {
                    egui::CentralPanel::default()
                        .show(c, |ui| out = badge(ui, rect, Id::new(id), count, enabled));
                },
            );
            assert!(result.platform_output.commands.is_empty());
            out.unwrap()
        };
        let (slot, clicked) = frame(1, 1, true, vec![]);
        assert!(!clicked);
        let pos = slot.center();
        let event = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(1, 1, true, vec![Event::PointerMoved(pos)]);
        frame(1, 1, true, vec![event(true)]);
        assert!(!frame(2, 1, true, vec![event(false)]).1);
        frame(2, 1, true, vec![event(true)]);
        assert!(!frame(2, 2, true, vec![event(false)]).1);
        frame(2, 2, true, vec![event(true)]);
        assert!(!frame(2, 2, false, vec![event(false)]).1);
        frame(2, 2, true, vec![]);
        frame(2, 2, true, vec![event(true)]);
        assert!(!frame(2, 2, true, vec![Event::Text("x".into()), event(false)]).1);
        frame(2, 2, true, vec![event(true)]);
        assert!(frame(2, 2, true, vec![event(false)]).1);
        assert!(!frame(2, 2, true, vec![]).1);
    }
}
