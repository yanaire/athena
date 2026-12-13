//! Form replies are allowed to change only the visit and draft that issued them.
//! The job queue owns completion; dropping a ticket neither cancels nor retries a write.
use super::{App, Job, Settings, Value, json, rows, s};
use crate::jobs::Reply;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};

fn fingerprint(bindings: &Value) -> u64 {
    let mut hash = DefaultHasher::new();
    bindings.hash(&mut hash);
    hash.finish()
}

#[derive(Default)]
pub(super) struct Replies {
    project: Option<Ticket>,
    binding: Option<Ticket>,
}

struct Ticket {
    serial: u64,
    generation: u64,
    environment: String,
    access: u64,
    project: String,
    thread: String,
    archived: bool,
    page: Option<usize>,
    root: String,
    form: Form,
}

enum Form {
    Project {
        name: String,
        named: bool,
    },
    Binding {
        key: String,
        command: String,
        condition: String,
        upsert: bool,
        before: u64,
    },
}

impl Form {
    fn root_key(&self) -> &'static str {
        match self {
            Self::Project { named: true, .. } => "newProjectsRoot",
            Self::Project { named: false, .. } => "scratchWorkspaceRoot",
            Self::Binding { .. } => "keybindingsConfigPath",
        }
    }

    fn unchanged(&self, settings: &Settings) -> bool {
        match self {
            Self::Project { name, .. } => *name == settings.name,
            Self::Binding {
                key,
                command,
                condition,
                ..
            } => {
                *key == settings.key
                    && *command == settings.command
                    && *condition == settings.condition
            }
        }
    }
}

impl Ticket {
    fn issued(app: &App, form: Form) -> Self {
        Self {
            serial: app.jobs.last_issued(),
            generation: app.generation,
            environment: s(&app.config["environment"], "environmentId").into(),
            access: app.jobs.provider_clock().1,
            project: app.project.clone(),
            thread: app.thread.clone(),
            archived: app.archived,
            page: app.settings.visible.then_some(app.settings.tab),
            root: s(&app.config, form.root_key()).into(),
            form,
        }
    }

    fn editing(&self, settings: &Settings) -> bool {
        self.page == settings.visible.then_some(settings.tab) && self.form.unchanged(settings)
    }

    fn current(&self, app: &App) -> bool {
        self.generation == app.generation
            && !self.environment.is_empty()
            && self.environment == s(&app.config["environment"], "environmentId")
            && self.access == app.jobs.provider_clock().1
            && self.project == app.project
            && self.thread == app.thread
            && self.archived == app.archived
            && !self.root.is_empty()
            && self.root == s(&app.config, self.form.root_key())
            && self.editing(&app.settings)
    }
}

impl Settings {
    pub(super) fn enter_form_tab(&mut self, tab: usize) {
        if !self.visible || self.tab != tab {
            self.form_replies = Replies::default();
        }
    }
}

impl App {
    pub(super) fn observe_form_edits(&mut self) {
        // Do not resurrect an old submit if the user subsequently undoes an edit.
        if self
            .settings
            .form_replies
            .project
            .as_ref()
            .is_some_and(|t| !t.current(self) || !self.jobs.busy(Job::NewProject))
        {
            self.settings.form_replies.project = None;
        }
        if self
            .settings
            .form_replies
            .binding
            .as_ref()
            .is_some_and(|t| !t.current(self) || !self.jobs.busy(Job::Bindings))
        {
            self.settings.form_replies.binding = None;
        }
    }

    pub(super) fn request_project(&mut self, named: bool) {
        if self.jobs.busy(Job::NewProject) {
            return;
        }
        let name = self.settings.name.clone();
        if named {
            self.load(
                Job::NewProject,
                "projects.createNew",
                json!({"name":name.trim()}),
            );
        } else {
            self.load(Job::NewProject, "projects.ensureScratch", json!({}));
        }
        self.settings.form_replies.project =
            Some(Ticket::issued(self, Form::Project { name, named }));
    }

    pub(crate) fn request_binding(&mut self, method: &'static str, input: Value) {
        let st = &self.settings;
        let upsert = method == "server.upsertKeybinding";
        let exact = if upsert {
            let mut expected = json!({"key":st.key,"command":st.command});
            if !st.condition.trim().is_empty() {
                expected["when"] = json!(st.condition.trim());
            }
            input == expected
        } else {
            method == "server.removeKeybinding" && rows(&st.custom, "bindings").contains(&input)
        };
        if !exact {
            return;
        }
        let form = Form::Binding {
            key: st.key.clone(),
            command: st.command.clone(),
            condition: st.condition.clone(),
            upsert,
            before: fingerprint(&self.config["keybindings"]),
        };
        self.load(Job::Bindings, method, input);
        self.settings.form_replies.binding = Some(Ticket::issued(self, form));
    }

    pub(crate) fn receive_form_reply(&mut self, reply: Reply, archive_changed_through: u64) {
        let pending = match reply.job {
            Job::Bindings => &mut self.settings.form_replies.binding,
            Job::NewProject => &mut self.settings.form_replies.project,
            _ => return,
        };
        let Some(ticket) =
            pending.take_if(|t| t.serial == reply.serial && t.generation == reply.generation)
        else {
            return;
        };
        if reply.serial <= archive_changed_through || !ticket.current(self) {
            return;
        }
        let data = match reply.result {
            Ok(data) => data,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        match ticket.form {
            Form::Project { name, named } => {
                let target = if named {
                    Path::new(&ticket.root).join(name.trim())
                } else {
                    ticket.root.into()
                };
                let project = s(&data, "projectId");
                if project.trim().is_empty()
                    || target.to_str() != data["workspaceRoot"].as_str()
                    || rows(&self.shell, "projects").iter().any(|p| {
                        p["id"] == project
                            && (p["deletedAt"].is_string()
                                || p["workspaceRoot"] != data["workspaceRoot"])
                    })
                {
                    return;
                }
                let before = self.jobs.last_issued();
                self.create(project.into());
                // Dirty file, busy launcher or no provider: create() kept the editor in place.
                if self.jobs.last_issued() > before && self.jobs.busy(Job::Create) {
                    self.settings.visible = false;
                    if named {
                        self.settings.name.clear();
                    }
                }
                if let Some(message) = data["commitError"].as_str() {
                    self.error = Some(message.into());
                }
            }
            Form::Binding {
                upsert,
                before,
                command,
                ..
            } => {
                // A failed read-back also returns the built-in shortcuts. Even an
                // exact-looking default is not evidence that this write took effect.
                if rows(&data, "issues")
                    .iter()
                    .any(|issue| issue["kind"] == "keybindings.malformed-config")
                {
                    self.error.get_or_insert_with(|| {
                        crate::locale::tr(
                            "Could not reload shortcut settings to verify the change.",
                            "단축키 설정을 다시 읽지 못해 변경 사항을 확인할 수 없습니다.",
                        )
                        .into()
                    });
                    return;
                }
                let bindings = &data["keybindings"];
                if !bindings.is_array()
                    || (upsert
                        && !rows(&data, "keybindings")
                            .iter()
                            .any(|r| r["command"] == command && r["shortcut"].is_object()))
                    || (fingerprint(&self.config["keybindings"]) != before
                        && self.config["keybindings"] != *bindings)
                {
                    return;
                }
                self.config["keybindings"] = bindings.clone();
                self.load(Job::CustomKeys, "desktop.customShortcuts", json!({}));
                if upsert {
                    self.settings.key.clear();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
