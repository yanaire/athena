//! Retain only a gesture, not a copy or digest of the registration.
use super::*;
use crate::settings::{agents, confirmation, registry};

#[derive(Default)]
pub(super) struct Intent {
    visit: Option<(u64, u64, (i64, u64))>,
    pressed: Option<egui::Id>,
    continuous: bool,
    stale: bool,
}

impl Editor {
    // Check the entire identity space. Missing lists are permitted on a
    // first setup; a malformed list or duplicate must not become an upsert.
    fn registration<'a>(&self, settings: &'a Value) -> Result<Option<&'a Value>, ()> {
        let id = s(&self.host, "id");
        let kind = s(&self.host, "kind");
        if id.trim().is_empty()
            || id == "local"
            || !settings.is_object()
            || !matches!(kind, "ssh" | "eas" | "simlock")
        {
            return Err(());
        }
        let mut found = None;
        for key in ["deviceHosts", "easDeviceHosts", "simlockDeviceHosts"] {
            let Some(list) = settings.get(key) else {
                continue;
            };
            for row in list.as_array().ok_or(())? {
                if row["id"] != id {
                    continue;
                }
                if found.is_some()
                    || key != collection(kind)
                    || row["kind"].as_str().unwrap_or("ssh") != kind
                {
                    return Err(());
                }
                found = Some(row);
            }
        }
        if self.existing != found.is_some() {
            return Err(());
        }
        Ok(found)
    }

    fn observe(&mut self, old: &Value, next: &Value) {
        self.retire();
        let (Ok(before), Ok(after)) = (self.registration(old), self.registration(next)) else {
            self.intent.stale = true;
            return;
        };
        self.intent.stale |= before != after;
    }

    pub(super) fn retire(&mut self) {
        self.edited();
        self.intent.visit = None;
    }

    pub(super) fn edited(&mut self) {
        self.remove = false;
        self.intent.pressed = None;
        self.intent.continuous = false;
    }

    pub(super) fn begin(
        &mut self,
        ui: &Ui,
        config: &Value,
        generation: u64,
        clock: (i64, u64),
        ready: bool,
    ) {
        self.intent.stale |= self.registration(&config["settings"]).is_err();
        let pass = ui.ctx().cumulative_pass_nr();
        let ready = ready
            && !self.intent.stale
            && !Policy::from_config(config).locked(collection(s(&self.host, "kind")))
            && ui.input(|i| i.focused && !i.events.contains(&egui::Event::WindowFocused(false)));
        let mixed = ui.input(|i| {
            use egui::{Event, ImeEvent, Key};
            let release = i.pointer.primary_released();
            let key = i.key_pressed(Key::Enter) || i.key_pressed(Key::Space);
            // Enter/Space can activate the focused Save while the pointer
            // activates Remove, or Confirm while Cancel is clicked.
            if key && (release || i.pointer.primary_pressed() || i.pointer.primary_down()) {
                return true;
            }
            (release || key)
                && i.raw.events.iter().any(|event| match event {
                    Event::Ime(ImeEvent::Preedit(v) | ImeEvent::Commit(v)) => !v.is_empty(),
                    Event::Text(_)
                    | Event::Paste(_)
                    | Event::Cut
                    | Event::Key {
                        key: Key::Delete | Key::Backspace,
                        pressed: true,
                        ..
                    } => release,
                    _ => false,
                })
        });
        self.intent.continuous = ready
            && !mixed
            && self.intent.visit.is_some_and(|(last, owner, revision)| {
                pass.checked_sub(last) == Some(1) && generation == owner && clock == revision
            });
        if !self.intent.continuous {
            self.retire();
        }
        self.intent.visit = ready.then_some((pass, generation, clock));
        if ui.input(|i| {
            i.pointer.primary_pressed()
                || !(i.pointer.primary_down() || i.pointer.primary_released())
        }) {
            self.intent.pressed = None;
        }
    }

    pub(super) fn enable_actions(&self, ui: &mut Ui) {
        if self.intent.stale {
            caption(
                ui,
                tr(
                    "This host changed. Go back and reopen the editor.",
                    "호스트가 변경됐습니다. 목록으로 돌아가 편집기를 다시 여세요.",
                ),
            );
        }
        if self.intent.visit.is_none() {
            ui.disable();
        }
    }

    pub(super) fn clicked(&mut self, response: egui::Response) -> bool {
        if !self.intent.continuous {
            response.surrender_focus();
            return false;
        }
        confirmation::clicked(response, &mut self.intent.pressed)
    }
}

impl App {
    // Only successful results that passed receive's generation gate. Some
    // paths replace settings directly, before the subsequent config refresh.
    pub(crate) fn observe_device_config(&mut self, job: Job, data: &Value) {
        let next = match job {
            Job::Config => {
                if self.config["environment"]["environmentId"]
                    != data["environment"]["environmentId"]
                {
                    self.tools.device.retire_power();
                    self.leave_device_settings();
                    return;
                }
                &data["settings"]
            }
            Job::Settings
            | Job::ProviderSettings
            | Job::GeneratorSave
            | Job::UsageSettings
            | Job::Agent(agents::Operation::Save) => data,
            _ => return,
        };
        self.tools.device.retire_power();
        if let Some(editor) = self.tools.device.editor.as_mut() {
            editor.observe(&self.config["settings"], next);
        }
    }

    pub(super) fn device_form_ready(&self, clock: (i64, u64)) -> bool {
        // Registration has its own early reply path, before receive's
        // common gate. Do not start an editor during that replacement.
        self.settings.visible
            && self.settings.tab == 11
            && !s(&self.config["environment"], "environmentId")
                .trim()
                .is_empty()
            && self.jobs.provider_catalog_ready(clock)
            && !self.jobs.busy(Job::Registry(registry::Operation::Prepare))
            && !self.jobs.busy(Job::Registry(registry::Operation::Register))
    }
}

#[cfg(test)]
mod tests;
