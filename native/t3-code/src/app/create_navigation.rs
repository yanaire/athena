//! A Create response is not permission to modify whichever thread is visible.
//! Hold only the destination and the short-lived ownership of optional follow-ups.
use super::{App, Job, ThreadTarget, Value, s};
mod blank;

#[derive(PartialEq, Eq)]
struct Visit {
    epoch: u64,
    environment: String,
    root: String,
    clock: (i64, u64),
}

pub(super) struct Ticket {
    serial: u64,
    project: String,
    thread: String,
    force_local: bool,
    link: Option<Visit>,
    ordinary: Option<egui::Id>,
}

impl Ticket {
    pub(super) fn issued(app: &App, project: String, thread: String, clock: (i64, u64)) -> Self {
        let link = app.link_scope(&project, clock);
        Self {
            serial: app.jobs.last_issued(),
            project,
            thread,
            force_local: app.commands.force_local,
            link,
            ordinary: None,
        }
    }

    fn matches(&self, serial: u64, data: &Value) -> bool {
        let row = &data["projection"]["thread"];
        self.serial == serial
            && data["resumed"] == false
            && data["threadId"] == self.thread
            && row["id"] == self.thread
            && row["projectId"] == self.project
            && row.get("archivedAt").is_some_and(Value::is_null)
            && row.get("deletedAt").is_some_and(Value::is_null)
    }
}

impl App {
    fn link_scope(&self, project: &str, clock: (i64, u64)) -> Option<Visit> {
        let epoch = self.forge.link_visit(project)?;
        if self.settings.visible
            || self.tools.dirty()
            || self.permission_pending()
            || !self.jobs.provider_catalog_ready(clock)
            || [
                Job::Access,
                Job::ApplyPermission,
                Job::Open,
                Job::Focus,
                Job::MoveThread,
                Job::UpdateProject,
                Job::Handoff,
                Job::Rewind,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
        {
            return None;
        }
        let env = s(&self.config["environment"], "environmentId");
        let target = ThreadTarget {
            env,
            project,
            thread: "",
            generation: self.generation,
            shell: &self.shell,
            detail: &Value::Null,
            row: &Value::Null,
        };
        let project = target.resolve_project()?;
        Some(Visit {
            epoch,
            environment: env.to_owned(),
            root: s(project, "workspaceRoot").to_owned(),
            clock,
        })
    }

    pub(super) fn discard_create(&mut self) {
        self.pending_create = None;
        self.commands.force_local = false;
        self.finish_forge_thread(false);
        self.settings.metrics.triage = None;
    }

    pub(super) fn complete_create(&mut self, serial: u64, data: &Value) {
        let Some(ticket) = self.pending_create.take() else {
            self.discard_create();
            return;
        };
        if !ticket.matches(serial, data)
            || (self.forge.awaiting_link()
                && !ticket.link.as_ref().is_some_and(|visit| {
                    self.link_scope(&ticket.project, visit.clock).as_ref() == Some(visit)
                }))
        {
            self.discard_create();
            return;
        }

        // switch() may refuse to leave an edited file or an active rewind.
        // Its refresh must use the active list, but a refusal must not change lists.
        let previous = self.generation;
        let archived = std::mem::take(&mut self.archived);
        self.switch(ticket.project.clone(), ticket.thread.clone());
        if self.generation == previous
            || self.project != ticket.project
            || self.thread != ticket.thread
        {
            self.archived = archived;
            self.discard_create();
            return;
        }
        self.query.clear();
        self.fresh_composer = true;
        self.commands.blank_visit = blank::receipt(ticket.ordinary, self.generation, data);
        // switch() ends the Forge visit. A concurrent config/access change
        // can still retire the optional write; never retry or navigate back.
        if self.forge.awaiting_link()
            && !ticket
                .link
                .is_some_and(|visit| self.jobs.provider_catalog_ready(visit.clock))
        {
            self.discard_create();
            return;
        }
        self.commands.force_local = false;
        self.finish_forge_thread(true);
        if let Some(prompt) = self.settings.metrics.triage.take() {
            self.draft.text = prompt;
            self.focus = true;
        }
        if !ticket.force_local && self.project_row()["defaultThreadEnvMode"] == "worktree" {
            self.tools.review.default_worktree();
        }
    }
}

#[test]
fn only_the_issued_fresh_target_can_complete_a_create() {
    use serde_json::json;
    let ticket = Ticket {
        serial: 8,
        project: "p".into(),
        thread: "new".into(),
        force_local: false,
        link: None,
        ordinary: None,
    };
    let reply = json!({"threadId":"new","resumed":false,
        "projection":{"thread":{"id":"new","projectId":"p","archivedAt":null,"deletedAt":null}}});
    assert!(ticket.matches(8, &reply));
    assert!(!ticket.matches(7, &reply));
    for (key, wrong) in [
        ("/threadId", json!("old")),
        ("/resumed", json!(true)),
        ("/projection/thread/id", json!("old")),
        ("/projection/thread/projectId", json!("other")),
        ("/projection/thread/archivedAt", json!("now")),
        ("/projection/thread/deletedAt", json!("now")),
    ] {
        let mut changed = reply.clone();
        *changed.pointer_mut(key).unwrap() = wrong;
        assert!(!ticket.matches(8, &changed), "{key}");
        let (path, field) = key.rsplit_once('/').unwrap();
        changed
            .pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(!ticket.matches(8, &changed), "absent {field}");
    }
}
