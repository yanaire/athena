//! Keep a confirmation or press on the same live guest target. This is
//! transient UI state, not authority to bypass the server's checks.
use super::*;
use egui::Id;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Scope {
    key: Id,
    pub(super) can_send: bool,
}

pub(super) struct Visit {
    scope: Scope,
    first: u64,
    last: u64,
}

impl Guest {
    pub(super) fn observe(&mut self, scope: Option<Scope>, pass: u64) -> u64 {
        let old = self.visit.take();
        if let Some(mut visit) = old
            && Some(visit.scope) == scope
            && visit.last.checked_add(1) == Some(pass)
        {
            visit.last = pass;
            let first = visit.first;
            self.visit = Some(visit);
            return first;
        }
        self.confirm = None;
        self.visit = scope.map(|scope| Visit {
            scope,
            first: pass,
            last: pass,
        });
        pass
    }
}

pub(super) fn controls(ui: &mut Ui, first: u64, phase: &str, show: impl FnOnce(&mut Ui)) {
    ui.push_id((first, phase), |ui| ui.horizontal_wrapped(show));
}

// Only IDs and live states. Never store/hash the invitation URL, display
// name, message text, attachments, or a copy of the guest projection.
fn share_key(share: &Value) -> Option<Id> {
    if share.is_null() {
        return Some(Id::NULL);
    }
    let id = share["id"].as_str().filter(|v| !v.trim().is_empty())?;
    let mut key = Id::new((id, share["guestName"].is_string()));
    let mut ids = std::collections::HashSet::new();
    for message in share["messages"].as_array()? {
        let id = message["id"].as_str().filter(|v| !v.trim().is_empty())?;
        if !ids.insert(id) {
            return None;
        }
        if message["status"] == "pending" {
            key = key.with(id);
        }
    }
    Some(key)
}

impl App {
    pub(super) fn guest_scope(&self) -> Option<Scope> {
        let target = self.command_target()?;
        self.settings.ready_checkout(&target)?;
        let thread = &self.detail["thread"];
        let share = share_key(&thread["guestShare"])?;
        if share != share_key(&target.row["guestShare"])?
            || self.jobs.busy(Job::Guest)
            || self.jobs.busy(Job::Mutate)
        {
            return None;
        }
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock) {
            return None;
        }
        // A pending mode change or approval must not authorize a new send.
        // It does not prevent a freshly confirmed stop or dismissal.
        let selection = &thread["modelSelection"];
        let can_send = self.sending.is_none()
            && !self.jobs.busy(Job::Send)
            && !self.permission_pending()
            && !self.jobs.busy(Job::ApplyPermission)
            && !prompt_pending(target.row, &self.detail)
            && !self.provider.is_empty()
            && !self.model.is_empty()
            && selection["instanceId"] == self.provider
            && selection["model"] == self.model
            && thread["runtimeMode"] == self.runtime
            && known_mode_label(&self.runtime).is_some()
            && target.row["runtimeMode"] == thread["runtimeMode"]
            && target.row["modelSelection"] == *selection;
        let mut key = Id::new((
            target.generation,
            target.env,
            target.project,
            target.thread,
            clock,
            self.config["settings"]["guestSharingEnabled"] == true,
            share,
            &self.provider,
            &self.model,
            &self.runtime,
        ));
        for run in rows(&self.detail, "runs")
            .iter()
            .filter(|r| r["completedAt"].is_null())
        {
            key = key.with((
                run["id"].as_str().filter(|v| !v.trim().is_empty())?,
                run["status"] == "queued",
                run["queueHeld"] == true,
            ));
        }
        Some(Scope { key, can_send })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_does_not_follow_a_replacement_or_return_after_a_gap() {
        let mut guest = Guest::default();
        let a = Scope {
            key: Id::new("share-a"),
            can_send: true,
        };
        let b = Scope {
            key: Id::new("share-b"),
            ..a
        };
        for changed in [
            None,
            Some(b),
            Some(Scope {
                can_send: false,
                ..a
            }),
        ] {
            assert_eq!(guest.observe(Some(a), 10), 10);
            guest.confirm = Some("close");
            assert_eq!(guest.observe(Some(a), 11), 10);
            assert_eq!(guest.confirm, Some("close"));
            assert_eq!(guest.observe(changed, 12), 12);
            assert!(guest.confirm.is_none());
            assert_eq!(guest.observe(Some(a), 13), 13);
            guest.confirm = Some("open");
            assert_eq!(guest.observe(Some(a), 15), 15);
            assert!(guest.confirm.is_none());
        }
    }

    #[test]
    fn pending_decisions_belong_to_unique_message_ids_on_one_share() {
        let mut share = json!({"id":"a","messages":[{"id":"one","status":"pending"}]});
        let first = share_key(&share).unwrap();
        share["messages"][0]["text"] = json!("synthetic");
        assert_eq!(share_key(&share), Some(first));
        share["id"] = json!("b");
        assert_ne!(share_key(&share), Some(first));
        share["id"] = json!("a");
        share["messages"][0]["status"] = json!("sent");
        assert_ne!(share_key(&share), Some(first));
        share["messages"] = json!([{"id":"two","status":"pending"}]);
        assert_ne!(share_key(&share), Some(first));
        share["messages"] = json!([{"id":"two"},{"id":"two","status":"pending"}]);
        assert!(share_key(&share).is_none());
    }
}
