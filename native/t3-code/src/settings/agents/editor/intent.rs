//! A gesture is valid only within one editor visit. Keep no second copy or
//! digest of the transport, its values, or the import it came from.
use super::*;
use crate::settings::{confirmation, registry};

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Action {
    Back,
    Save,
    BeginRemove,
    ConfirmRemove,
    Cancel,
}

struct Owner {
    generation: u64,
    opened: u64,
    environment: String,
    project: String,
    scope: Scope,
}

impl Owner {
    fn current(&self, app: &App) -> bool {
        app.settings.visible
            && app.settings.tab == 9
            && app.generation == self.generation
            && self.scope == app.settings.agents.scope
            && self.scope != Scope::Thread
            && self.project == app.project
            && (self.scope == Scope::All || !self.project.is_empty())
            && !self.environment.trim().is_empty()
            && self.environment == s(&app.config["environment"], "environmentId")
    }
}

#[derive(Default)]
pub(super) struct Intent {
    owner: Option<Owner>,
    stale: bool,
    last: Option<(u64, (i64, u64))>,
    continuous: bool,
    pressed: Option<egui::Id>,
}

impl Intent {
    pub(super) fn clicked(&mut self, response: egui::Response) -> bool {
        if !self.continuous {
            response.surrender_focus();
            return false;
        }
        confirmation::clicked(response, &mut self.pressed)
    }
}

fn owned<'a>(settings: &'a Value, scope: Scope, project: &str) -> Option<&'a Value> {
    if !settings.is_object() {
        return None;
    }
    let root = match scope {
        Scope::All => settings,
        Scope::Project if !project.is_empty() => {
            let projects = settings.get("projectSettingsOverrides");
            if projects.is_some_and(|v| !v.is_object()) {
                return None;
            }
            let entry = projects.and_then(|v| v.get(project));
            if entry.is_some_and(|v| !v.is_object()) {
                return None;
            }
            entry.unwrap_or(&Value::Null)
        }
        _ => return None,
    };
    if root.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return None;
    }
    Some(root)
}

impl Editor {
    // tools.list is effective: a flag-only project row is inherited, not
    // an editable transport. Its name is still valid for a NEW override.
    fn original_present(&self, list: &Value, settings: &Value) -> bool {
        let Some(owner) = &self.intent.owner else {
            return false;
        };
        let Some(root) = owned(settings, owner.scope, &owner.project) else {
            return false;
        };
        let Some(name) = &self.original else {
            return true;
        };
        let mut matches = rows(list, "mcpServers")
            .iter()
            .filter(|v| s(v, "name") == name);
        let from = if owner.scope == Scope::All {
            "settings"
        } else {
            "project"
        };
        matches.next().is_some_and(|v| v["definedBy"] == from)
            && matches.next().is_none()
            && matches!(
                s(&root["mcpServers"][name]["transport"], "type"),
                "http" | "stdio"
            )
    }

    fn observe(&mut self, old: &Value, next: &Value, list: &Value) {
        self.retire();
        self.intent.stale |= !self.original_present(list, next);
        if let (Some(owner), Some(name)) = (&self.intent.owner, &self.original) {
            self.intent.stale |= owned(old, owner.scope, &owner.project)
                .map(|v| &v["mcpServers"][name])
                != owned(next, owner.scope, &owner.project).map(|v| &v["mcpServers"][name]);
        }
    }

    pub(super) fn retire(&mut self) {
        self.intent.last = None;
        self.edited();
    }

    pub(super) fn edited(&mut self) {
        self.remove = false;
        self.intent.pressed = None;
        self.intent.continuous = false;
    }

    pub(super) fn begin(&mut self, ui: &Ui, clock: (i64, u64), ready: bool) {
        let pass = ui.ctx().cumulative_pass_nr();
        let focused =
            ui.input(|i| i.focused && !i.events.contains(&egui::Event::WindowFocused(false)));
        // A focused Save and a pointer on Remove can activate together.
        // Do not turn either gesture (or a coalesced edit) into consent.
        let mixed = ui.input(|i| {
            use egui::{Event, ImeEvent, Key};
            let release = i.pointer.primary_released();
            let key = i.key_pressed(Key::Enter) || i.key_pressed(Key::Space);
            if key && (release || i.pointer.primary_pressed() || i.pointer.primary_down()) {
                return true;
            }
            (release || key)
                && i.raw.events.iter().any(|e| match e {
                    Event::Ime(ImeEvent::Preedit(v) | ImeEvent::Commit(v)) => !v.is_empty(),
                    Event::Text(_)
                    | Event::Paste(_)
                    | Event::Cut
                    | Event::Key {
                        key: Key::Backspace | Key::Delete,
                        pressed: true,
                        ..
                    } => release,
                    _ => false,
                })
        });
        self.intent.continuous = ready
            && focused
            && !mixed
            && self
                .intent
                .last
                .is_some_and(|(prev, rev)| pass.checked_sub(prev) == Some(1) && rev == clock);
        if !self.intent.continuous {
            self.edited();
        }
        self.intent.last = (ready && focused).then_some((pass, clock));
        if ui.input(|i| {
            i.pointer.primary_pressed()
                || !(i.pointer.primary_down() || i.pointer.primary_released())
        }) {
            self.intent.pressed = None;
        }
    }

    pub(super) fn lock(&self, policy: Policy<'_>, save: bool) -> Option<String> {
        self.original
            .as_deref()
            .and_then(|n| policy.setting(&format!("mcpServers.{n}")))
            .or_else(|| {
                if save {
                    policy.setting(&format!("mcpServers.{}", self.name.trim()))
                } else {
                    None
                }
            })
    }

    pub(super) fn stale(&self) -> bool {
        self.intent.stale
    }
    pub(in crate::settings::agents) fn visit_id(&self) -> u64 {
        self.intent.owner.as_ref().map_or(0, |o| o.opened)
    }
}

impl App {
    pub(in crate::settings::agents) fn bind_server_editor(&mut self, opened: u64) {
        let state = &mut self.settings.agents;
        if let Some(edit) = &mut state.editor {
            edit.intent.owner = Some(Owner {
                opened,
                generation: self.generation,
                environment: s(&self.config["environment"], "environmentId").into(),
                project: self.project.clone(),
                scope: state.scope,
            });
            edit.intent.stale = !edit.original_present(&state.list, &self.config["settings"]);
        }
    }

    pub(super) fn editor_current(&self) -> bool {
        self.settings
            .agents
            .editor
            .as_ref()
            .and_then(|e| e.intent.owner.as_ref())
            .is_some_and(|o| o.current(self))
    }

    pub(super) fn editor_ready(&self, clock: (i64, u64)) -> bool {
        let state = &self.settings.agents;
        self.editor_current()
            && state.editor.as_ref().is_some_and(|e| {
                !e.stale() && e.original_present(&state.list, &self.config["settings"])
            })
            && self.jobs.provider_catalog_ready(clock)
            && !self.jobs.busy(Job::Agent(List))
            && !self.jobs.busy(Job::Registry(registry::Operation::Prepare))
            && !self.jobs.busy(Job::Registry(registry::Operation::Register))
    }

    // Only applied replies reach this hook. Retire even on an identical
    // redacted refresh; latch an observed target change across A -> B -> A.
    pub(crate) fn observe_agent_config(&mut self, job: Job, data: &Value) {
        let state = &mut self.settings.agents;
        let Some(edit) = &mut state.editor else {
            return;
        };
        let old = &self.config["settings"];
        let next = match job {
            Job::Config => {
                if self.config["environment"]["environmentId"]
                    != data["environment"]["environmentId"]
                {
                    self.reset_agent_tools();
                    return;
                }
                &data["settings"]
            }
            Job::Settings
            | Job::ProviderSettings
            | Job::GeneratorSave
            | Job::UsageSettings
            | Job::Agent(Save) => data,
            Job::Agent(List) => {
                edit.observe(old, old, data);
                return;
            }
            _ => return,
        };
        edit.observe(old, next, &state.list);
    }
}

#[cfg(test)]
mod tests;
