//! Per-window evidence of an edit, not a draft index. Never fingerprint
//! content, serialize a mark, or infer ownership from restored drafts.
use super::{App, Job, Value, awareness, menu, rows, s};
use crate::app::{Draft, ThreadTarget};
use egui::{Event, Id, ImeEvent, Response};
use std::collections::HashMap;

#[derive(Clone, Copy)]
enum Input {
    Typed,
    Attached,
}

impl Input {
    fn remains(self, draft: &Draft) -> bool {
        match self {
            Self::Typed => !draft.text.trim().is_empty(),
            Self::Attached => matches!(&draft.attachments[..], [a]
                if !s(a, "id").trim().is_empty()
                    && matches!(s(a,"type"), "image"|"file")
                    && a["sizeBytes"].as_u64().is_some_and(|n| n > 0)),
        }
    }
}

#[derive(Default)]
pub(super) struct Marks {
    profile: Option<Id>,
    edit: Option<(Id, Input)>,
    upload: Option<(Id, u64)>,
    parked: HashMap<Id, (Id, Input)>,
}

pub(super) fn local(row: &Value) -> bool {
    awareness::listed(row)
        && matches!(
            (s(row, "createdBy"), s(row, "creationSource")),
            ("user", "web") | ("system", "server")
        )
        && row["handoff"].is_null()
        && row["guestShare"].is_null()
        && row["delegatedFrom"].is_null()
        && !super::guest(row)
}

impl App {
    // Identity metadata only. The model picker check is a veto, never a
    // source of ownership or an instruction to pick a different provider.
    pub(super) fn mark_scope(&self, row: &Value) -> Option<Id> {
        let thread = s(row, "id");
        let project = s(row, "projectId");
        let env = s(&self.config["environment"], "environmentId");
        let instance = s(&row["modelSelection"], "instanceId");
        let clock = self.jobs.provider_clock();
        let root = ThreadTarget {
            env,
            project,
            thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row,
        };
        let folder = root.resolve_project()?;
        let mut candidates = rows(&self.config, "providers")
            .iter()
            .filter(|p| p["instanceId"] == instance);
        let provider = candidates.next()?;
        if self.archived
            || self.hidden
            || !local(row)
            || [
                thread,
                project,
                env,
                s(folder, "createdAt"),
                s(row, "createdAt"),
            ]
            .iter()
            .any(|v| v.trim().is_empty() || v.trim() != *v)
            || row.get("environmentId").is_some_and(|v| v != env)
            || row.get("providerInstanceId").is_some_and(|v| v != instance)
            || !(row["worktreePath"].is_null() || !s(row, "worktreePath").trim().is_empty())
            || menu::unique(&self.shell, thread)? != row
            || candidates.next().is_some()
            || provider.get("environmentId").is_some_and(|v| v != env)
            || !self.jobs.provider_catalog_ready(clock)
            || !crate::commands::draft_provider_eligible(&self.config, provider, project)
        {
            return None;
        }
        Some(Id::new((
            clock,
            env,
            project,
            s(folder, "workspaceRoot"),
            s(folder, "createdAt"),
            thread,
            s(row, "createdAt"),
            s(row, "worktreePath"),
            instance,
            s(provider, "driver"),
            s(row, "createdBy"),
        )))
    }

    pub(crate) fn edit_visit(&self) -> Option<Id> {
        if self.pending_sync
            || self.sending.is_some()
            || self.voice.busy()
            || self.stash_open
            || self.composer_covered()
            || self.commands.ime_active()
            || self.commands.palette
            || self.commands.picker.open()
            || self.permission_pending()
            || self.awaiting_composer_reply()
            || self.guest.dialog_open()
            || [
                Job::Send,
                Job::Fork,
                Job::SideSend,
                Job::Rewind,
                Job::Shell,
                Job::Thread,
            ]
            .into_iter()
            .any(|j| self.jobs.busy(j))
            || self.jobs.current_revision()? != self.shell["snapshotSequence"].as_u64()?
        {
            return None;
        }
        let t = self.command_target()?;
        self.settings.ready_checkout(&t)?;
        let current = &t.detail["thread"];
        if !local(current)
            || current["createdAt"] != t.row["createdAt"]
            || current["createdBy"] != t.row["createdBy"]
            || current["modelSelection"]["instanceId"] != self.provider
            || t.row["modelSelection"]["instanceId"] != self.provider
            || current
                .get("providerInstanceId")
                .is_some_and(|v| v != &self.provider)
        {
            return None;
        }
        Some(self.mark_scope(t.row)?.with(t.generation))
    }

    pub(crate) fn observe_draft_editor(&mut self, r: &Response) {
        self.observe_mention_editor(r);
        if !r.changed() {
            // History replaces the text before TextEdit sees the key.
            if self.inbox.marks.edit.is_some() && r.has_focus() && r.ctx.input(|i| i.raw.events.iter().any(|e| matches!(e,
                Event::Key{key:egui::Key::ArrowUp|egui::Key::ArrowDown,pressed:true,modifiers,..} if modifiers.is_none()
            ))) { self.inbox.marks.edit=None; }
            return;
        }
        let direct = r.enabled()
            && r.has_focus()
            && r.id == crate::commands::composer_id(&self.thread)
            && r.ctx.memory(|m| m.had_focus_last_frame(r.id))
            && r.ctx.input(|i| {
                let mut commit = None;
                for event in &i.events {
                    match event {
                        Event::Text(v) | Event::Paste(v) | Event::Ime(ImeEvent::Commit(v))
                            if commit.is_none() =>
                        {
                            commit = Some(v)
                        }
                        Event::Ime(ImeEvent::Enabled | ImeEvent::Disabled)
                        | Event::Key { pressed: false, .. }
                        | Event::PointerMoved(_)
                        | Event::MouseMoved(_) => (),
                        Event::Key { modifiers, .. }
                            if !modifiers.command && !modifiers.alt && !modifiers.ctrl => {}
                        _ => return false,
                    }
                }
                i.focused
                    && commit.is_some_and(|v| !v.trim().is_empty() && self.draft.text.ends_with(v))
            });
        self.inbox.marks.edit = if direct {
            self.edit_visit().map(|owner| (owner, Input::Typed))
        } else {
            None
        };
    }

    pub(crate) fn observe_draft_job(&mut self, job: Job) {
        match job {
            Job::Attachment => {
                self.inbox.marks.upload = self
                    .edit_visit()
                    .filter(|_| self.draft.attachments.is_empty())
                    .map(|id| (id, self.jobs.last_issued()));
            }
            Job::Send | Job::Fork | Job::SideSend | Job::Rewind => {
                self.inbox.marks.edit = None;
                self.inbox.marks.upload = None;
            }
            _ => (),
        }
    }

    pub(crate) fn finish_draft_attachment(&mut self, serial: u64) {
        if let Some((id, issued)) = self.inbox.marks.upload.take()
            && issued == serial
            && self.edit_visit() == Some(id)
            && Input::Attached.remains(&self.draft)
        {
            self.inbox.marks.edit = Some((id, Input::Attached));
        }
    }

    pub(crate) fn park_draft_mark(&mut self, next: &str) {
        let key = Id::new(&self.thread);
        self.inbox.marks.parked.remove(&key);
        self.inbox.marks.parked.remove(&Id::new(next));
        self.inbox.marks.upload = None;
        if let Some((id, kind)) = self.inbox.marks.edit.take()
            && next != self.thread
            && kind.remains(&self.draft)
            && self.edit_visit() == Some(id)
            && let Some(scope) = self.command_target().and_then(|t| self.mark_scope(t.row))
        {
            self.inbox.marks.profile = Some(self.mark_profile());
            self.inbox.marks.parked.insert(key, (scope, kind));
        }
    }

    pub(super) fn has_draft_mark(&self, row: &Value) -> bool {
        if self.inbox.marks.parked.is_empty() {
            return false;
        }
        let thread = s(row, "id");
        self.inbox
            .marks
            .parked
            .get(&Id::new(thread))
            .is_some_and(|&(scope, kind)| {
                thread != self.thread
                    && self.query.trim().is_empty()
                    && !self.pending_sync
                    && self.settings.thread_snapshot_ready()
                    && !self.jobs.busy(Job::Shell)
                    && !self.jobs.busy(Job::Thread)
                    && self.command_target().is_some_and(|t| {
                        local(t.row)
                            && local(&t.detail["thread"])
                            && self.settings.ready_checkout(&t).is_some()
                    })
                    && self.shell["snapshotSequence"]
                        .as_u64()
                        .is_some_and(|r| self.jobs.current_revision() == Some(r))
                    && self.drafts.get(thread).is_some_and(|d| kind.remains(d))
                    && self.mark_scope(row) == Some(scope)
            })
    }

    fn mark_profile(&self) -> Id {
        Id::new((
            self.jobs.provider_clock(),
            s(&self.config["environment"], "environmentId"),
        ))
    }

    pub(crate) fn reconcile_draft_marks(&mut self, refreshed: bool) {
        if self.archived
            || self.hidden
            || self
                .inbox
                .marks
                .profile
                .is_some_and(|p| p != self.mark_profile())
        {
            self.inbox.marks = Marks::default();
            return;
        }
        if self.inbox.marks.edit.is_some() || self.inbox.marks.upload.is_some() {
            let current = self.edit_visit();
            let marks = &mut self.inbox.marks;
            marks.edit = marks
                .edit
                .filter(|(id, kind)| Some(*id) == current && kind.remains(&self.draft));
            marks.upload = marks
                .upload
                .filter(|(id, _)| Some(*id) == current && self.jobs.busy(Job::Attachment));
        }
        // Snapshot transitions, not paint frames. Never walk unrelated drafts.
        if !refreshed || self.inbox.marks.parked.is_empty() {
            return;
        }
        let mut old = std::mem::take(&mut self.inbox.marks.parked);
        for row in rows(&self.shell, "threads") {
            let thread = s(row, "id");
            let key = Id::new(thread);
            if let Some((scope, kind)) = old.remove(&key)
                && thread != self.thread
                && self.drafts.get(thread).is_some_and(|d| kind.remains(d))
                && self.mark_scope(row) == Some(scope)
            {
                self.inbox.marks.parked.insert(key, (scope, kind));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Draft, Input, local};
    use serde_json::json;

    #[test]
    fn only_unshared_local_rows_can_carry_a_mark() {
        let row = json!({"createdBy":"user","creationSource":"web"});
        assert!(local(&row));
        assert!(local(
            &json!({"createdBy":"system","creationSource":"server"})
        ));
        for rejected in [
            json!({}),
            json!({"createdBy":"user"}),
            json!({"createdBy":"agent","creationSource":"web"}),
            json!({"createdBy":"user","creationSource":"provider"}),
        ] {
            assert!(!local(&rejected));
        }
        for (key, value) in [
            ("guestShare", json!({})),
            ("pendingGuestMessageCount", json!(1)),
            ("handoff", json!({"state":"pending"})),
            ("delegatedFrom", json!({})),
            ("archivedAt", json!("now")),
            ("deletedAt", json!("now")),
            ("lineage", json!({"sideChat":true})),
        ] {
            let mut blocked = row.clone();
            blocked[key] = value;
            assert!(!local(&blocked), "{key}");
        }
    }

    #[test]
    fn typed_evidence_does_not_transfer_to_an_attachment() {
        let mut draft = Draft {
            text: "  초안\n".into(),
            attachments: vec![json!({"id":"a","type":"file","sizeBytes":1})],
        };
        assert!(Input::Typed.remains(&draft));
        draft.text = " \n\t".into();
        assert!(!Input::Typed.remains(&draft));
        assert!(Input::Attached.remains(&draft));
    }

    #[test]
    fn attachment_evidence_requires_one_recognized_nonempty_file_or_image() {
        let mut draft = Draft {
            text: "Text alone".into(),
            ..Draft::default()
        };
        assert!(!Input::Attached.remains(&draft));
        for kind in ["file", "image"] {
            draft.attachments = vec![json!({"id":"a","type":kind,"sizeBytes":1})];
            assert!(Input::Attached.remains(&draft));
            draft
                .attachments
                .push(json!({"id":"b","type":kind,"sizeBytes":2}));
            assert!(!Input::Attached.remains(&draft));
        }
        for invalid in [
            json!({"id":" ","type":"file","sizeBytes":1}),
            json!({"id":"a","type":"other","sizeBytes":1}),
            json!({"id":"a","type":"image"}),
            json!({"id":"a","type":"image","sizeBytes":0}),
        ] {
            draft.attachments = vec![invalid];
            assert!(!Input::Attached.remains(&draft));
        }
    }
}
