//! A permission change belongs to one conversation. Keep showing the last
//! confirmed value, and don't submit a draft against an optimistic value.
use super::*;

#[derive(Debug, PartialEq)]
enum Waiting {
    Command(u64),
    ProjectionAfter(u64),
}

#[derive(Debug, PartialEq)]
pub(super) struct PermissionWrite {
    project: String,
    thread: String,
    waiting: Waiting,
}

impl PermissionWrite {
    fn owns(&self, project: &str, thread: &str) -> bool {
        self.project == project && self.thread == thread
    }

    fn received(&mut self, serial: u64, issued: u64) -> bool {
        if self.waiting != Waiting::Command(serial) {
            return false;
        }
        // A projection issued before the response could still contain the
        // previous mode, even if it is delivered after the response.
        self.waiting = Waiting::ProjectionAfter(issued);
        true
    }

    fn confirmed(&self, serial: u64, thread: &Value) -> bool {
        matches!(self.waiting, Waiting::ProjectionAfter(last) if serial > last)
            && self.owns(s(thread, "projectId"), s(thread, "id"))
            && crate::chat::known_mode_label(s(thread, "runtimeMode")).is_some()
    }
}

impl App {
    pub(crate) fn permission_pending(&self) -> bool {
        self.permission_write
            .as_ref()
            .is_some_and(|w| w.owns(&self.project, &self.thread))
    }

    pub(crate) fn request_mode(&mut self, mode: &'static str) {
        if self.jobs.busy(Job::ApplyPermission)
            || self.permission_pending()
            || self.runtime == mode
            || !self.can_choose_permission(mode)
        {
            return;
        }
        self.command(
            Job::ApplyPermission,
            json!({"type":"thread.runtime-mode.set","runtimeMode":mode}),
        );
        self.permission_write = Some(PermissionWrite {
            project: self.project.clone(),
            thread: self.thread.clone(),
            waiting: Waiting::Command(self.jobs.last_issued()),
        });
    }

    pub(super) fn permission_reply(&mut self, reply: Reply) {
        let Some(write) = self.permission_write.as_mut() else {
            return;
        };
        if !write.received(reply.serial, self.jobs.last_issued()) {
            return;
        }
        // No activation or retry on a late response. A later visit always
        // requests a new projection, so only refresh a still visible owner.
        if !write.owns(&self.project, &self.thread) {
            self.permission_write = None;
            return;
        }
        self.pending_sync = true;
        if self.generation == reply.generation
            && let Err(error) = reply.result
        {
            self.error = Some(error);
        }
    }

    pub(super) fn mode_observed(&mut self, serial: u64, row: &Value) {
        if self
            .permission_write
            .as_ref()
            .is_some_and(|w| w.owns(&self.project, &self.thread) && w.confirmed(serial, row))
        {
            self.permission_write = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_feedback_requires_new_projection_for_actual_thread() {
        let mut pending = PermissionWrite {
            project: "p".into(),
            thread: "t".into(),
            waiting: Waiting::Command(8),
        };
        let row = json!({"id":"t","projectId":"p","runtimeMode":"approval-required"});
        assert!(!pending.confirmed(12, &row));
        assert!(!pending.received(7, 10));
        assert!(pending.received(8, 10));
        assert!(!pending.received(8, 11));
        assert!(!pending.confirmed(10, &row));
        assert!(pending.confirmed(11, &row));
        for (field, value) in [
            ("projectId", "q"),
            ("id", "s"),
            ("runtimeMode", ""),
            ("runtimeMode", "other"),
        ] {
            let mut mismatch = row.clone();
            mismatch[field] = json!(value);
            assert!(!pending.confirmed(11, &mismatch));
        }
        let mut changed = row;
        changed["runtimeMode"] = json!("full-access");
        assert!(pending.confirmed(11, &changed));
    }
}
