//! One uninterrupted gesture on a complete, current editor. The only
//! document bytes copied are the final platform command's payload.
use super::{App, Job, Panel};
use egui::{Context, Event, Id, Key, PointerButton, Rect, Ui, WidgetInfo, WidgetType, vec2};

pub(super) struct Button {
    pass: u64,
    id: Id,
    rect: Rect,
    focused: bool,
    held: bool,
    // Transient output handle; cleared at the end of this same frame.
    pending: Option<Check>,
}

struct Check {
    ctx: Context,
    clock: (i64, u64),
    copy: bool,
}

#[derive(PartialEq)]
pub(super) enum Gesture {
    Hold,
    Release,
    Key,
}

// Use raw events too: a shortcut or another editor may already have
// consumed part of a mixed input batch by the time the panel is drawn.
pub(super) fn gesture(ctx: &Context, rect: Rect, mut held: bool) -> Option<Gesture> {
    ctx.input(|i| {
        if i.modifiers.any()
            || i.events
                .iter()
                .any(|e| matches!(e, Event::Key { repeat: true, .. }))
        {
            return None;
        }
        let mut released = false;
        let mut key = None;
        let mut key_up = false;
        let mut space = false;
        for event in &i.raw.events {
            match event {
                Event::PointerMoved(p) if !held || rect.contains(*p) => {}
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pos,
                    pressed,
                    modifiers,
                } if rect.contains(*pos)
                    && modifiers.is_none()
                    && *pressed != held
                    && !released
                    && key.is_none() =>
                {
                    held = *pressed;
                    released = !held;
                }
                Event::Key {
                    key: k @ (Key::Enter | Key::Space),
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.is_none() && !held && !released && key.is_none() => key = Some(*k),
                Event::Key {
                    key: k,
                    pressed: false,
                    modifiers,
                    ..
                } if modifiers.is_none() && key == Some(*k) && !key_up => key_up = true,
                Event::Text(t) if t == " " && key == Some(Key::Space) && !space && !key_up => {
                    space = true
                }
                _ => return None,
            }
        }
        if held {
            Some(Gesture::Hold)
        } else if released {
            Some(Gesture::Release)
        } else {
            key.map(|_| Gesture::Key)
        }
    })
}

impl App {
    fn file_copy_clock(&self, ctx: &Context) -> Option<(i64, u64)> {
        let t = &self.tools;
        let clock = self.jobs.provider_clock();
        if t.panel != Panel::Files
            || !self.owns_file()
            || t.file_owner.as_ref()?.access_at_read != clock.1
            || !self.jobs.provider_catalog_ready(clock)
            || t.file.trim().is_empty()
            || t.preview
            || t.text.is_empty()
            || t.preview_revision
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            || t.reset_file_editor
            || t.saving.is_some()
            || t.opening.is_some()
            || self.file_copy_blocked(ctx, None)
        {
            return None;
        }
        Some(clock)
    }

    pub(super) fn file_copy_blocked(&self, ctx: &Context, own_menu: Option<Id>) -> bool {
        [
            Job::Read,
            Job::Save,
            Job::Files,
            Job::Open,
            Job::Focus,
            Job::Access,
            Job::ApplyPermission,
            Job::Create,
            Job::Rewind,
            Job::Thread,
            Job::Shell,
            Job::GrantFolder,
            Job::UpdateProject,
            Job::MoveThread,
        ]
        .into_iter()
        .any(|job| self.jobs.busy(job))
            || self.commands.ime_active()
            || self.commands.find
            || self.commands.palette
            || self.commands.picker.open()
            || self.composer_covered()
            || self.rename.is_some()
            || self.stash_open
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.forge.open()
            || self.awaiting_composer_reply()
            || self.permission_pending()
            || (egui::Popup::is_any_open(ctx)
                && own_menu.is_none_or(|id| !egui::Popup::is_id_open(ctx, id)))
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || !ctx.input(|i| i.focused)
            || ctx.dragged_id().is_some()
    }

    pub(super) fn file_copy_button(&mut self, ui: &mut Ui, editor: Id, gap: Option<Rect>) {
        let pass = ui.ctx().cumulative_pass_nr();
        if !ui.is_enabled()
            || self
                .tools
                .file_copy
                .as_ref()
                .is_some_and(|b| b.pass == pass)
        {
            return;
        }
        let Some(clock) = self.file_copy_clock(ui.ctx()) else {
            self.tools.file_copy = None;
            return;
        };
        let width = gap
            .map_or_else(|| ui.available_width(), |r| r.width())
            .min(24.);
        if width < 19. {
            return;
        }
        let rect = if let Some(row) = gap {
            if row.height() < 19. {
                return;
            }
            Rect::from_center_size(
                row.right_center() - vec2(width * 0.5, 0.),
                vec2(width, row.height().min(28.)),
            )
        } else {
            ui.allocate_space(vec2(width, 28.)).1
        };
        if !ui.clip_rect().contains_rect(rect) || !ui.is_rect_visible(rect) {
            return;
        }
        let old = self.tools.file_copy.take();
        let ctx = ui.ctx();
        let id = editor.with(("copy-contents", ctx.viewport_id(), clock, gap.is_some()));
        let r = ui.interact(rect, id, egui::Sense::click());
        let label = crate::locale::tr("Copy contents", "내용 복사");
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), label));
        let r = r
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label);
        let p = rect.center();
        let visuals = ui.style().interact(&r);
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(rect, 4., visuals.weak_bg_fill);
        }
        let stroke = visuals.fg_stroke;
        ui.painter().line(
            vec![p + vec2(-6., 3.), p + vec2(-6., -7.), p + vec2(3., -7.)],
            stroke,
        );
        ui.painter().rect_stroke(
            Rect::from_min_size(p + vec2(-3., -4.), vec2(9., 11.)),
            1.,
            stroke,
            egui::StrokeKind::Inside,
        );

        let old =
            old.filter(|b| b.pass.checked_add(1) == Some(pass) && b.id == id && b.rect == rect);
        let action = old.as_ref().and_then(|b| gesture(ctx, rect, b.held));
        let active = r.enabled() && ctx.layer_id_at(p) == Some(r.layer_id);
        let keyboard = action == Some(Gesture::Key)
            && old.is_some_and(|b| b.focused)
            && r.has_focus()
            && r.clicked();
        let pointer = action == Some(Gesture::Release) && r.clicked_by(PointerButton::Primary);
        let focused = active && r.has_focus();
        let held = active && action == Some(Gesture::Hold) && r.is_pointer_button_down_on();
        let copy = active && (keyboard || pointer);
        self.tools.file_copy = Some(Button {
            pass,
            id,
            rect,
            focused,
            held,
            pending: (focused || held || copy).then(|| Check {
                ctx: ctx.clone(),
                clock,
                copy,
            }),
        });
    }

    pub(super) fn finish_file_copy(&mut self) {
        let Some(b) = self.tools.file_copy.as_mut() else {
            return;
        };
        let Some(Check { ctx, clock, copy }) = b.pending.take() else {
            return;
        };
        if b.pass != ctx.cumulative_pass_nr()
            || self.file_copy_clock(&ctx) != Some(clock)
            || !ctx.output(|o| o.commands.is_empty())
        {
            self.tools.file_copy = None;
        } else if copy {
            ctx.copy_text(self.tools.text.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, Pos2, RawInput};

    fn read(events: Vec<Event>, held: bool) -> Option<Gesture> {
        let ctx = Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(24., 28.));
        let mut result = None;
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| result = gesture(ctx, rect, held),
        );
        result
    }
    fn primary(pressed: bool) -> Event {
        Event::PointerButton {
            pos: egui::pos2(8., 8.),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn a_release_cannot_be_borrowed_from_another_editor_or_a_drag() {
        assert!(matches!(
            read(vec![primary(true)], false),
            Some(Gesture::Hold)
        ));
        assert!(matches!(
            read(vec![primary(false)], true),
            Some(Gesture::Release)
        ));
        assert!(read(vec![primary(false)], false).is_none());
        assert!(
            read(
                vec![Event::PointerMoved(egui::pos2(80., 30.)), primary(false)],
                true
            )
            .is_none()
        );
    }

    #[test]
    fn mixed_input_is_not_a_whole_document_copy() {
        for other in [
            Event::Copy,
            Event::Cut,
            Event::Ime(egui::ImeEvent::Disabled),
            primary(true),
        ] {
            assert!(read(vec![primary(false), other], true).is_none());
        }
    }
}
