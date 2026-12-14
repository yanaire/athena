//! A file picked for this draft can finish after a checkout is moved, a
//! thread is archived, or a different environment is observed. Those changes
//! need not cause App::switch. Never reassign the host's reply to a new owner.
//! This guard stores no filename, file data, message, or account information.
use super::{App, ThreadTarget, s};
use crate::settings::Settings;
use egui::Id;

#[derive(Default)]
pub(super) struct Pending(Option<(u64, Id)>);

impl Pending {
    pub(super) fn bind(&mut self, serial: u64, visit: Id) {
        self.0 = Some((serial, visit));
    }

    fn observe(&mut self, visit: Option<Id>) {
        self.0 = self.0.filter(|(_, initial)| Some(*initial) == visit);
    }

    fn accept(&mut self, serial: u64, visit: Option<Id>) -> bool {
        let Some((issued, owner)) = self.0 else {
            return false;
        };
        if issued != serial {
            return false;
        }
        self.0 = None;
        Some(owner) == visit
    }
}

fn visit(target: &ThreadTarget<'_>, settings: &Settings, access: u64) -> Option<Id> {
    if target.thread.trim().is_empty() {
        return None;
    }
    let project = settings.ready_checkout(target)?;
    // Editing text or selecting a different model on the same conversation
    // is fine. A changed checkout or observed access epoch needs a new pick.
    Some(Id::new((
        "attachment-visit",
        target.generation,
        target.env,
        target.project,
        target.thread,
        s(project, "workspaceRoot"),
        &target.row["worktreePath"],
        access,
    )))
}

impl App {
    pub(super) fn attachment_visit(&self) -> Option<Id> {
        visit(
            &self.command_target()?,
            &self.settings,
            self.jobs.provider_clock().1,
        )
    }

    pub(super) fn observe_attachment_visit(&mut self) {
        if self.attachment_receipt.0.is_some() {
            // Also invalidate A -> B -> A if B was seen between two paint passes.
            let now = self.attachment_visit();
            self.attachment_receipt.observe(now);
        }
    }

    pub(super) fn accept_attachment(&mut self, serial: u64) -> bool {
        let now = self.attachment_visit();
        self.attachment_receipt.accept(serial, now)
    }

    pub(super) fn attachment_changed(&mut self) {
        self.error.get_or_insert_with(|| {
            crate::locale::tr(
                "Could not confirm the current conversation. Choose the file again.",
                "현재 대화를 확인할 수 없습니다. 파일을 다시 선택해 주세요.",
            )
            .to_owned()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn proof_requires_consistent_live_checkout_not_a_fixed_model_or_title() {
        let settings = Settings::default();
        let row = json!({"id":"a","projectId":"p"});
        let shell = json!({"threads":[row],"projects":[{"id":"p","workspaceRoot":"/workspace"}]});
        let detail = json!({"thread":row});
        let mut target = ThreadTarget {
            env: "local",
            project: "p",
            thread: "a",
            generation: 2,
            shell: &shell,
            detail: &detail,
            row: &shell["threads"][0],
        };
        let expected = visit(&target, &settings, 4).unwrap();
        assert_ne!(visit(&target, &settings, 5), Some(expected));
        target.env = "other";
        assert_ne!(visit(&target, &settings, 4), Some(expected));
        target.env = "local";
        target.generation += 1;
        assert_ne!(visit(&target, &settings, 4), Some(expected));
        target.generation -= 1;
        let mut refreshed = detail.clone();
        refreshed["thread"]["title"] = json!("Renamed");
        refreshed["thread"]["modelSelection"] = json!({"model":"another"});
        target.detail = &refreshed;
        assert_eq!(visit(&target, &settings, 4), Some(expected));
        let mut moved = shell.clone();
        moved["projects"][0]["workspaceRoot"] = json!("/elsewhere");
        target.shell = &moved;
        target.row = &moved["threads"][0];
        assert_ne!(visit(&target, &settings, 4), Some(expected));
        target.shell = &shell;
        target.row = &shell["threads"][0];
        let other = json!({"thread":{"id":"a","projectId":"p","worktreePath":"/tree"}});
        target.detail = &other;
        assert_eq!(visit(&target, &settings, 4), None);
        let deleted = json!({"thread":{"id":"a","projectId":"p","deletedAt":"deleted"}});
        target.detail = &deleted;
        assert_eq!(visit(&target, &settings, 4), None);
        let mut duplicate = shell.clone();
        duplicate["threads"].as_array_mut().unwrap().push(row);
        target.shell = &duplicate;
        target.detail = &refreshed;
        assert_eq!(visit(&target, &settings, 4), None);
    }

    #[test]
    fn accept_a_current_receipt_once_and_ignore_a_superseded_serial() {
        let mut pending = Pending::default();
        let visit = Id::new("current");
        assert!(!pending.accept(1, Some(visit)));
        pending.bind(1, visit);
        pending.observe(Some(visit));
        pending.bind(2, visit);
        assert!(!pending.accept(1, Some(visit)));
        assert!(pending.accept(2, Some(visit)));
        assert!(!pending.accept(2, Some(visit)));
    }

    #[test]
    fn owner_lost_or_replaced_never_revives_a_pending_receipt() {
        let a = Id::new("first");
        for other in [None, Some(Id::new("other"))] {
            let mut pending = Pending::default();
            pending.bind(1, a);
            pending.observe(other);
            pending.observe(Some(a));
            assert!(!pending.accept(1, Some(a)));
            pending.bind(2, a);
            assert!(!pending.accept(2, other));
            assert!(!pending.accept(2, Some(a)));
            pending.bind(3, a);
            assert!(pending.accept(3, Some(a)));
        }
    }
}
