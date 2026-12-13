//! The sidebar can switch workspaces underneath the non-modal settings
//! window. A visible editor is never authority to mutate the new selection.
use super::*;
use crate::app::ThreadTarget;
use std::collections::VecDeque;

#[derive(PartialEq)]
struct Owner {
    env: String,
    project: String,
    root: String,
}

struct Visit {
    owner: Owner,
    thread: String,
    checkout: String,
    generation: u64,
    original_title: String,
    displayed_title: String,
    title_edited: bool,
    #[cfg(test)]
    title_points: [egui::Pos2; 2],
    widget: egui::Id,
    after: u64,
}

struct Draft {
    title: Option<String>,
    name: String,
    command: String,
    setup: bool,
}

#[derive(Default)]
pub(super) struct Editor {
    active: Option<Visit>,
    // Never serialize these fields, restore confirmation, or copy a stale
    // project snapshot into a new editor.
    drafts: VecDeque<(Owner, Draft)>,
    wait_shell: Option<u64>,
    wait_detail: Option<u64>,
}

impl ThreadTarget<'_> {
    pub(super) fn editable_project(&self) -> Option<&Value> {
        if self.thread.is_empty() {
            return if self.detail["thread"].is_null() {
                self.resolve_project()
            } else {
                None
            };
        }
        let project = self.resolve()?;
        let path = &self.detail["thread"]["worktreePath"];
        if *path != self.row["worktreePath"]
            || !(path.is_null() || path.as_str().is_some_and(|p| !p.trim().is_empty()))
        {
            return None;
        }
        Some(project)
    }
}

impl Editor {
    pub(super) fn ready(&self, target: &ThreadTarget<'_>) -> bool {
        self.wait_shell.is_none() && (self.wait_detail.is_none() || target.thread.is_empty())
    }

    // Native snapshots need not carry an environment tag. After a profile
    // replacement require *newly issued* reads, not just a late arrival.
    fn observe(&mut self, job: Job, serial: u64) {
        let fence = match job {
            Job::Shell => &mut self.wait_shell,
            Job::Thread => &mut self.wait_detail,
            _ => return,
        };
        if fence.is_some_and(|after| serial > after) {
            *fence = None;
        }
    }
}

impl Settings {
    // An explicitly selected archived row still needs both post-profile reads.
    pub(crate) fn thread_snapshot_ready(&self) -> bool {
        self.editor.wait_shell.is_none() && self.editor.wait_detail.is_none()
    }

    pub(crate) fn ready_checkout<'a>(&self, target: &'a ThreadTarget<'_>) -> Option<&'a Value> {
        if !self.editor.ready(target) {
            return None;
        }
        target.editable_project()
    }

    pub(crate) fn replace_project_profile(&mut self, after: u64) {
        self.form_replies = Default::default();
        self.park_project();
        self.editor = Editor {
            wait_shell: Some(after),
            wait_detail: Some(after),
            ..Default::default()
        };
    }

    pub(crate) fn park_project(&mut self) {
        let visit = self.editor.active.take();
        let title = s(&self.workspace, "title");
        let draft = Draft {
            title: visit
                .as_ref()
                .filter(|v| title != v.original_title)
                .map(|_| title.to_owned()),
            name: std::mem::take(&mut self.script_name),
            command: std::mem::take(&mut self.script_command),
            setup: std::mem::take(&mut self.run_setup),
        };
        if let Some(visit) = visit
            && (draft.title.is_some()
                || !draft.name.is_empty()
                || !draft.command.is_empty()
                || draft.setup)
        {
            self.editor.drafts.push_front((visit.owner, draft));
            self.editor.drafts.truncate(8);
        }
        self.workspace = Value::Null;
        self.scan = Value::Null;
        self.layout = Value::Null;
        self.removing = false;
    }

    pub(super) fn bind_project(&mut self, target: &ThreadTarget<'_>, after: u64) {
        self.park_project();
        let Some(project) = target
            .editable_project()
            .filter(|_| self.editor.ready(target))
        else {
            return;
        };
        let owner = Owner {
            env: target.env.into(),
            project: target.project.into(),
            root: s(project, "workspaceRoot").into(),
        };
        self.workspace = project.clone();
        if let Some(i) = self.editor.drafts.iter().position(|(k, _)| *k == owner)
            && let Some((_, draft)) = self.editor.drafts.remove(i)
        {
            if let Some(title) = draft.title {
                self.workspace["title"] = json!(title);
            }
            self.script_name = draft.name;
            self.script_command = draft.command;
            self.run_setup = draft.setup;
        }
        self.editor.active = Some(Visit {
            owner,
            thread: target.thread.into(),
            checkout: s(&target.detail["thread"], "worktreePath").into(),
            generation: target.generation,
            original_title: s(project, "title").into(),
            displayed_title: s(&self.workspace, "title").into(),
            title_edited: false,
            #[cfg(test)]
            title_points: Default::default(),
            widget: egui::Id::new(id()),
            after,
        });
    }

    fn visit(&self, target: &ThreadTarget<'_>) -> Option<&Visit> {
        let v = self.editor.active.as_ref()?;
        (self.visible
            && self.tab == 1
            && v.generation == target.generation
            && v.owner.env == target.env
            && v.owner.project == target.project
            && v.thread == target.thread
            && v.checkout == s(&target.detail["thread"], "worktreePath")
            && self.workspace["id"] == v.owner.project
            && self.workspace["workspaceRoot"] == v.owner.root
            && target.editable_project()?["workspaceRoot"] == v.owner.root)
            .then_some(v)
    }

    // The server baseline can change during a visit. A restored draft is
    // also initially displayed text, not a new edit in the new window.
    fn title_candidate(&self, target: &ThreadTarget<'_>) -> Option<&str> {
        let v = self.visit(target)?;
        let next = s(&self.workspace, "title").trim();
        (v.title_edited
            && !next.is_empty()
            && next != v.displayed_title.trim()
            && next != v.original_title.trim()
            && next != s(target.editable_project()?, "title").trim())
        .then_some(next)
    }

    pub(super) fn project_title(
        &mut self,
        ui: &mut Ui,
        target: &ThreadTarget<'_>,
        busy: bool,
    ) -> Option<String> {
        let mut title = s(&self.workspace, "title").to_owned();
        let field = ui.text_edit_singleline(&mut title);
        if field.changed() {
            self.editor.active.as_mut()?.title_edited = true;
            self.workspace["title"] = json!(title);
        }
        let candidate = self.title_candidate(target).filter(|_| !busy);
        let save = ui.add_enabled(candidate.is_some(), egui::Button::new("이름 저장"));
        let output = candidate.filter(|_| save.clicked()).map(str::to_owned);
        #[cfg(test)]
        {
            self.editor.active.as_mut()?.title_points =
                [field.interact_rect.center(), save.interact_rect.center()];
        }
        output
    }

    fn allowed(&self, target: &ThreadTarget<'_>, job: Job, input: &Value) -> bool {
        let Some(v) = self.visit(target) else {
            return false;
        };
        match job {
            Job::Layout | Job::GrantFolder => input["projectId"] == v.owner.project,
            Job::UpdateProject => {
                input["projectId"] == v.owner.project
                    && match input["type"].as_str() {
                        Some("project.update") => input.get("title").is_none_or(|sent| {
                            self.title_candidate(target)
                                .is_some_and(|candidate| sent == candidate)
                        }),
                        Some("project.delete") => self.removing,
                        _ => false,
                    }
            }
            Job::Scan => input["workspaceRoot"] == v.owner.root,
            Job::MoveThread => !v.thread.is_empty() && input["threadId"] == v.thread,
            _ => false,
        }
    }

    fn accepts(
        &self,
        target: &ThreadTarget<'_>,
        job: Job,
        serial: u64,
        data: Option<&Value>,
    ) -> bool {
        // Jobs::receive already drops superseded serials for these jobs.
        let Some(v) = self.visit(target) else {
            return false;
        };
        serial > v.after
            && data.is_none_or(|p| {
                p.get("environmentId")
                    .is_none_or(|env| env == v.owner.env.as_str())
                    && (job != Job::Scan || p["workspaceRoot"] == v.owner.root)
                    && (!matches!(job, Job::UpdateProject | Job::GrantFolder)
                        || (p["id"] == v.owner.project && p["workspaceRoot"] == v.owner.root))
            })
    }

    // Git's shared catalog is untagged and can briefly precede a changed
    // workspace root. Don't offer actions on another checkout's folders.
    pub(super) fn project_folder(&self, folder: &Value) -> bool {
        let path = s(folder, "path");
        if path.is_empty() {
            return false;
        }
        if folder["discovered"] == true {
            use std::path::{Component, Path};
            return Path::new(path)
                .strip_prefix(s(&self.workspace, "workspaceRoot"))
                .is_ok_and(|relative| {
                    !relative.as_os_str().is_empty()
                        && relative
                            .components()
                            .all(|part| matches!(part, Component::Normal(_)))
                });
        }
        rows(&self.workspace, "trackedFolders").iter().any(|entry| {
            entry["discovered"] != true && entry["path"] == path && entry["name"] == folder["name"]
        })
    }

    pub(super) fn updated_workspace(&mut self, mut data: Value) {
        if let Some(v) = self.editor.active.as_mut() {
            let current = s(&self.workspace, "title");
            let title = s(&data, "title").to_owned();
            if current != v.original_title && current.trim() != title {
                data["title"] = json!(current);
            } else {
                v.title_edited = false;
                v.displayed_title.clone_from(&title);
            }
            v.original_title = title;
        }
        self.workspace = data;
    }
}

impl App {
    pub(super) fn project_parts(&mut self) -> (&mut Settings, ThreadTarget<'_>) {
        (
            &mut self.settings,
            ThreadTarget {
                env: s(&self.config["environment"], "environmentId"),
                project: &self.project,
                thread: &self.thread,
                generation: self.generation,
                shell: &self.shell,
                detail: &self.detail,
                row: rows(&self.shell, "threads")
                    .iter()
                    .find(|r| r["id"] == self.thread)
                    .unwrap_or(&Value::Null),
            },
        )
    }

    pub(super) fn project_visit(&mut self) -> Option<egui::Id> {
        if self.archived {
            return None;
        }
        let (editor, target) = self.project_parts();
        editor.visit(&target).map(|v| v.widget)
    }

    pub(crate) fn observe_project_scope(&mut self, job: Job, serial: u64) {
        self.settings.editor.observe(job, serial);
        if self.settings.editor.active.is_some() && self.project_visit().is_none() {
            self.settings.park_project();
        }
    }

    pub(crate) fn accepts_project_reply(
        &mut self,
        job: Job,
        serial: u64,
        data: Option<&Value>,
    ) -> bool {
        if self.archived {
            return false;
        }
        let (editor, target) = self.project_parts();
        editor.accepts(&target, job, serial, data)
    }

    pub(super) fn project_request(&mut self, job: Job, method: &'static str, input: Value) {
        let archived = self.archived;
        let (editor, target) = self.project_parts();
        if archived || !editor.allowed(&target, job, &input) {
            self.settings.park_project();
            return;
        }
        if input["type"] == "project.delete" {
            self.settings.removing = false;
        }
        self.load(job, method, input);
    }
}

#[cfg(test)]
mod tests;
