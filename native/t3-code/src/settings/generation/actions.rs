//! Activation belongs to a continuous visit to one form. No field contents,
//! credential, endpoint, or digest are part of the gesture.
use super::*;
use crate::settings::confirmation;

#[derive(Default)]
pub(super) struct Actions {
    visit: Option<(u64, u64, (i64, u64))>,
    pressed: Option<egui::Id>,
    continuous: bool,
    stale: bool,
}

impl Actions {
    pub(super) fn edited(&mut self) {
        // A real press on the next pass is allowed. A release alone is not.
        self.pressed = None;
        self.continuous = false;
    }

    pub(super) fn retire(&mut self) {
        self.visit = None;
        self.edited();
    }

    pub(super) fn begin(
        &mut self,
        ui: &mut Ui,
        generation: u64,
        clock: (i64, u64),
        ready: bool,
    ) -> bool {
        let pass = ui.ctx().cumulative_pass_nr();
        let focused =
            ui.input(|i| i.focused && !i.events.contains(&egui::Event::WindowFocused(false)));
        // Pointer release can blur a text field before TextEdit sees a
        // coalesced edit. Do not authorize either version in that batch.
        let mixed = ui.input(|i| {
            let released = i.pointer.primary_released();
            let activated =
                released || i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space);
            activated
                && i.raw.events.iter().any(|e| match e {
                    egui::Event::Ime(egui::ImeEvent::Preedit(v) | egui::ImeEvent::Commit(v)) => {
                        !v.is_empty()
                    }
                    egui::Event::Text(_)
                    | egui::Event::Paste(_)
                    | egui::Event::Cut
                    | egui::Event::Key {
                        key: egui::Key::Backspace | egui::Key::Delete,
                        pressed: true,
                        ..
                    } => released,
                    _ => false,
                })
        });
        self.continuous = !mixed
            && self.visit.is_some_and(|(previous, owner, revision)| {
                owner == generation && revision == clock && pass.checked_sub(previous) == Some(1)
            });
        self.visit = (ready && focused && !self.stale).then_some((pass, generation, clock));
        if self.visit.is_none() {
            self.continuous = false;
        }
        if !self.continuous
            || ui.input(|i| {
                i.pointer.primary_pressed()
                    || !(i.pointer.primary_down() || i.pointer.primary_released())
            })
        {
            self.pressed = None;
        }
        if self.stale {
            caption(
                ui,
                tr(
                    "These settings changed. Go back and reopen them before trying again.",
                    "설정이 변경됐습니다. 뒤로 가서 다시 연 다음 진행하세요.",
                ),
            );
        }
        self.continuous
    }

    pub(super) fn enabled(&self) -> bool {
        self.visit.is_some()
    }

    pub(super) fn clicked(&mut self, response: egui::Response) -> bool {
        if !self.continuous {
            response.surrender_focus();
            return false;
        }
        confirmation::clicked(response, &mut self.pressed)
    }
}

impl Writing {
    pub(super) fn retire_actions(&mut self) {
        self.actions.retire();
        if let Some(edit) = &mut self.edit {
            edit.remove = false;
            edit.actions.retire();
        }
    }
}

impl App {
    // A fresh config can hide a different registration behind the same ID
    // and redaction marker. Never transfer a pending gesture or confirmation.
    pub(crate) fn invalidate_generator_actions(&mut self, next: &Value) {
        let t = &mut self.settings.writing;
        if !t.visible {
            return;
        }
        let environment_changed =
            self.config["environment"]["environmentId"] != next["environment"]["environmentId"];
        let old = &self.config["settings"];
        let new = &next["settings"];
        let changed = |id: &str| old["textGenerators"].get(id) != new["textGenerators"].get(id);
        t.retire_actions();
        t.actions.stale |= environment_changed
            || changed(s(&t.choice, "instanceId"))
            || old["textGenerationModelSelection"] != new["textGenerationModelSelection"]
            || old["threadTitleInstructions"] != new["threadTitleInstructions"];
        if let Some(edit) = &mut t.edit {
            edit.actions.stale |= environment_changed
                || (edit.saved && changed(&edit.slug))
                || (edit.reference && old["secretProviders"] != new["secretProviders"]);
        }
    }
}

#[cfg(test)]
mod tests;
