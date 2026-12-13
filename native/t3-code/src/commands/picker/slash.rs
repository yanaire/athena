//! Complete the exact local /model command at the end of a live edit.
//! No provider calls, trigger state in saved drafts, or command execution.
use super::*;
use egui::{Event, Rect, text_edit::TextEditOutput};

const MODEL: &str = "/model";

fn matches(text: &str) -> bool {
    text.strip_suffix(MODEL)
        .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(char::is_whitespace))
}

struct Offer {
    editor: Id,
    key: Id,
    owner: Option<Id>,
    frame: u64,
    rect: Rect,
    visible: bool,
}

#[derive(Default)]
pub(super) struct Completion {
    offer: Option<Offer>,
    accept: bool,
}

impl Completion {
    // Run before take_send. A key in the same input batch as a paste or
    // edit cannot select unseen text, or send the old draft by accident.
    pub(crate) fn before(&mut self, ctx: &Context, editor: Id, text: &str) {
        self.accept = false;
        let offered = self.offer.as_ref().is_some_and(|v| v.editor == editor);
        let focused = ctx.memory(|m| {
            m.has_focus(editor) || (m.focused().is_none() && m.had_focus_last_frame(editor))
        });
        if !focused || !ctx.input(|i| i.focused) {
            return;
        }
        let mut escape = false;
        let mut tab = false;
        ctx.input_mut(|i| {
            if !offered {
                if !i.key_pressed(Key::Enter) && !i.key_pressed(Key::Tab) {
                    return;
                }
                // A single frame can contain multiple text fragments followed
                // by Enter. Look at just the final token, never copy a paste.
                let mut inserted = i
                    .events
                    .iter()
                    .rev()
                    .filter_map(|e| match e {
                        Event::Text(value) | Event::Paste(value) => Some(value.chars().rev()),
                        _ => None,
                    })
                    .flatten()
                    .peekable();
                if inserted.peek().is_none() {
                    return;
                }
                let mut tail = inserted.chain(text.chars().rev());
                if !MODEL.chars().rev().all(|c| tail.next() == Some(c))
                    || tail.next().is_some_and(|c| !c.is_whitespace())
                {
                    return;
                }
            }
            let mut actions = 0;
            i.events.retain(|e| {
                match e {
                    Event::Key {
                        key,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } => {
                        actions += 1;
                        match key {
                            Key::Enter | Key::Tab if *modifiers == Modifiers::NONE => {
                                tab |= *key == Key::Tab;
                                self.accept = offered && !*repeat;
                                return false;
                            }
                            Key::Enter if !modifiers.shift && !modifiers.alt => return false,
                            Key::Escape if offered && *modifiers == Modifiers::NONE => {
                                escape = true;
                                return false;
                            }
                            Key::ArrowDown | Key::ArrowUp
                                if offered && *modifiers == Modifiers::NONE =>
                            {
                                return false;
                            }
                            _ => {}
                        }
                    }
                    Event::Cut
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Ime(_)
                    | Event::PointerButton { .. } => actions += 1,
                    _ => {}
                }
                true
            });
            self.accept &= actions == 1;
        });
        if escape || tab {
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(editor);
            });
        }
        if escape {
            self.offer = None;
        }
    }

    fn after(&mut self, output: &TextEditOutput, text: &str, owner: Option<Id>) -> bool {
        let prior = self.offer.take();
        let field = &output.response;
        let ctx = &field.ctx;

        if !matches(text) || !field.interact_rect.is_positive() || !ctx.input(|i| i.focused) {
            return false;
        }
        let frame = ctx.cumulative_frame_nr();
        let key = Id::new(("model-command", field.id, text));
        let prior = prior.filter(|old| old.key == key && old.frame.saturating_add(1) >= frame);
        // A changed or unavailable account remains disabled for this edit.
        // Don't silently reinterpret a stale confirmation as ordinary Send.
        let owner = owner.filter(|o| prior.as_ref().is_none_or(|old| old.owner == Some(*o)));
        let edit = field.changed()
            && ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, Event::Text(_) | Event::Paste(_)))
            });
        // A restored draft, cursor move, programmatic update or IME preedit
        // isn't a typed command. Escape remains dismissed until the next edit.
        if !edit && prior.is_none() {
            return false;
        }
        let pointer = prior.as_ref().is_some_and(|old| {
            ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|p| old.rect.contains(p))
                    && (i.pointer.primary_down() || i.pointer.primary_released())
            })
        });
        let end = output
            .cursor_range
            .is_some_and(|r| r.is_empty() && r.primary.index == text.chars().count());
        if !(pointer || (field.has_focus() && end)) {
            return false;
        }
        let response = egui::Area::new(key.with(owner))
            .order(egui::Order::Foreground)
            .fixed_pos(field.interact_rect.left_top() + egui::vec2(3., -12.))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .sense(egui::Sense::hover())
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_width((field.interact_rect.width() - 20.).max(1.));
                        if owner.is_some() {
                            row(
                                ui,
                                Icon::Chat,
                                crate::locale::tr(
                                    "/model   Choose a model for this thread",
                                    "/model   이 대화의 모델 선택",
                                ),
                                true,
                            )
                        } else {
                            ui.disable();
                            row(
                                ui,
                                Icon::Chat,
                                crate::locale::tr(
                                    "Model picker unavailable · Retype or press Esc",
                                    "모델 선택 불가 · 다시 입력하거나 Esc",
                                ),
                                false,
                            )
                        }
                    })
                    .inner
            })
            .inner;
        let rect = response.interact_rect;
        let visible = rect.is_positive()
            && rect.contains(response.rect.center())
            && ctx.layer_id_at(rect.center()) == Some(response.layer_id);
        let confirmed = owner.is_some()
            && prior.is_some_and(|old| old.visible)
            && visible
            && !field.changed()
            && ((self.accept && field.has_focus() && end)
                || (pointer && response.clicked_by(egui::PointerButton::Primary)));
        if !confirmed {
            self.offer = Some(Offer {
                editor: field.id,
                frame,
                key,
                owner,
                rect,
                visible,
            });
        }
        confirmed
    }
}

impl Picker {
    fn command_owner(&self, config: &Value, active: (&str, &str)) -> Option<Id> {
        let visit = self.visit.as_ref()?;
        let current = items(config, &visit.project)
            .into_iter()
            .find(|i| i.key.instance == active.0 && i.key.slug == active.1)?;
        Some(Id::new((self.epoch, current.key, &config["managedPolicy"])))
    }
}

impl App {
    fn model_command_available(&self, ctx: &Context) -> bool {
        self.commands.ime_owner.is_none()
            && !self.commands.palette
            && !self.commands.picker.open()
            && !self.settings.visible
            && self.rename.is_none()
            && !self.stash_open
            && self.sending.is_none()
            && !self.jobs.busy(Job::Attachment)
            && !self.voice.busy()
            && !egui::Popup::is_any_open(ctx)
    }

    pub(crate) fn model_command_input(&mut self, ctx: &Context, editor: Id) {
        if self.model_command_available(ctx) {
            self.commands
                .picker
                .completion
                .before(ctx, editor, &self.draft.text);
        }
    }

    pub(crate) fn model_command_menu(&mut self, output: &TextEditOutput) {
        if !matches(&self.draft.text) || !self.model_command_available(&output.response.ctx) {
            self.commands.picker.completion = Completion::default();
            return;
        }
        self.observe_model_picker();
        let owner = self
            .commands
            .picker
            .command_owner(&self.config, (&self.provider, &self.model));
        if self
            .commands
            .picker
            .completion
            .after(output, &self.draft.text, owner)
        {
            self.commands.picker.open_at(
                output.response.interact_rect,
                &self.config,
                (&self.provider, &self.model),
            );
            if self.commands.picker.open() {
                self.draft
                    .text
                    .truncate(self.draft.text.len() - MODEL.len());
            }
        }
    }
}
#[cfg(test)]
mod tests;
