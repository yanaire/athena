//! Sending a message and launching another persistent thread are separate
//! writes. A receipt only arms the latter; the next UI pass owns the decision.
use super::*;
use crate::{
    commands::{composer_id, picker},
    jobs::Reply,
};
use std::time::{Duration, Instant};

pub(crate) struct Plan {
    origin: Id,
    destination: Id,
    before: u64,
    runs: usize,
    message: Option<String>,
    serial: Option<u64>,
    committed: Option<u64>,
    issued: Instant,
}

impl Plan {
    fn sent_run<'a>(&self, detail: &'a Value) -> Option<&'a Value> {
        let message = self.message.as_deref()?;
        let (last, prior) = rows(detail, "runs").split_last()?;
        (prior.len() == self.runs
            && !s(last, "id").trim().is_empty()
            && last["userMessageId"] == message
            && !prior
                .iter()
                .any(|old| old["userMessageId"] == message || old["id"] == last["id"]))
        .then_some(last)
    }

    fn confirm(mut self, sequence: u64) -> Option<Self> {
        if self.committed.is_some() || sequence <= self.before {
            return None;
        }
        self.committed = Some(sequence);
        Some(self)
    }
}

// Match the resolved chord, including custom bindings, against unconsumed
// input. Key releases and pointer motion alone don't revoke a follow-up.
fn uninterrupted(events: &[Event], mut chord: Option<(Key, Modifiers)>) -> bool {
    for event in events {
        match event {
            Event::Key { pressed: false, .. } | Event::MouseMoved(_) | Event::PointerMoved(_) => {}
            Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } if chord.take() == Some((*key, *modifiers)) => {}
            _ => return false,
        }
    }
    chord.is_none()
}

impl App {
    fn send_new_account(&self, id: &str) -> Option<Id> {
        let mut providers = rows(&self.config, "providers")
            .iter()
            .filter(|p| p["instanceId"] == id);
        let provider = providers.next()?;
        if providers.next().is_some()
            || !picker::eligible(&self.config, provider, &self.project)
            || provider
                .get("environmentId")
                .is_some_and(|v| v != &self.config["environment"]["environmentId"])
        {
            return None;
        }
        let settings = &self.config["settings"];
        Some(Id::new((
            id,
            &settings["providerInstances"][id],
            &settings["providers"][s(provider, "driver")],
            &settings["projectSettingsOverrides"][&self.project]["providerInstances"][id],
            &provider["driver"],
            &provider["auth"],
            &provider["supportedRuntimeModes"],
        )))
    }

    // A Send may itself change the revision, activity time, title and run
    // list. Never fingerprint those or retain any part of the outgoing draft.
    fn send_new_origin(&self, ctx: &Context, chord: Option<(Key, Modifiers)>) -> Option<Id> {
        if self.archived
            || !self.commands.composer_focus
            || self.commands.ime_active()
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.new_thread.is_some()
            || self.commands.permission_request.is_some()
            || self.commands.advance.is_some()
            || self.commands.force_local
            || self.composer_covered()
            || self.rename.is_some()
            || self.permission_pending()
            || self.awaiting_composer_reply()
            || self.related.has_local_input()
            || self.tools.dirty()
            || self.voice.busy()
            || self.outputs_sheet_layout(ctx)
            || !self.thread_navigation_owns_keys(ctx)
            || !ctx.memory(|m| m.has_focus(composer_id(&self.thread)))
            || !ctx.input(|i| {
                i.focused
                    && !i.pointer.any_down()
                    && i.raw.dropped_files.is_empty()
                    && i.raw.hovered_files.is_empty()
                    && uninterrupted(&i.raw.events, chord)
            })
            || [
                Job::Create,
                Job::Access,
                Job::ApplyPermission,
                Job::Attachment,
                Job::Mutate,
                Job::Guest,
                Job::Open,
                Job::Focus,
                Job::Rewind,
                Job::NewProject,
                Job::UpdateProject,
                Job::CustomKeys,
                Job::Bindings,
                Job::GrantFolder,
                Job::Setup,
                Job::Fork,
                Job::SideSend,
            ]
            .into_iter()
            .any(|j| self.jobs.busy(j))
        {
            return None;
        }
        let visit = self.palette_visit();
        let t = self.command_target()?;
        let project = self.settings.ready_checkout(&t)?;
        let thread = &t.detail["thread"];
        if !self.jobs.provider_catalog_ready(visit.clock)
            || rows(t.detail, "runs").is_empty()
            || Policy::from_config(&self.config).mode_denied(&self.runtime)
            || thread["runtimeMode"] != self.runtime
            || thread["interactionMode"] != if self.plan { "plan" } else { "default" }
            || thread["modelSelection"]["instanceId"] != self.provider
            || thread["modelSelection"]["model"] != self.model
            || [t.row, thread].iter().any(|row| {
                !row["guestShare"].is_null()
                    || row
                        .get("providerInstanceId")
                        .is_some_and(|v| v != &self.provider)
                    || row.get("runtimeMode").is_some_and(|v| v != &self.runtime)
                    || row["interactionMode"] != thread["interactionMode"]
                    || row.get("modelSelection").is_some_and(|v| {
                        v["instanceId"] != self.provider || v["model"] != self.model
                    })
                    || matches!(
                        s(&row["handoff"], "state"),
                        "pending" | "moving" | "departing" | "departed"
                    )
            })
        {
            return None;
        }
        let config = &self.config["settings"];
        Some(Id::new((
            visit,
            (
                &project["workspaceRoot"],
                &project["createdAt"],
                &t.row["createdAt"],
                &thread["createdAt"],
                &thread["worktreePath"],
            ),
            (
                self.send_new_account(&self.provider)?,
                &self.model,
                &self.options,
                &self.runtime,
                self.plan,
            ),
            self.settings.prefs.send_shortcut.key(),
            &self.config["managedPolicy"],
            &config["defaultRuntimeMode"],
            &config["defaultModelSelection"],
            &config["projectSettingsOverrides"][self.project.as_str()]["defaultModelSelection"],
        )))
    }

    fn send_new_destination(&self, ctx: &Context) -> Option<(Id, u64)> {
        // Use the current-project shortcut checks, including defaults, roots,
        // keybindings and policy. Never open a chooser or pick a substitute.
        let list = self.thread_destinations(ctx, Anchor::Shortcut)?;
        let selection = self.new_thread_selection(&self.project)?;
        let account = self.send_new_account(s(&selection, "instanceId"))?;
        Some((list.stamp.with((account, selection)), list.sequence))
    }

    // getThreadProjection returns no snapshot sequence. A fresh shell
    // alone must not authorize a launch if the detail refresh failed, or
    // another dispatch raced the one acknowledged by this receipt.
    fn send_new_published(&self, plan: &Plan) -> bool {
        let Some(target) = self.command_target() else {
            return false;
        };
        let thread = &target.detail["thread"];
        !s(thread, "updatedAt").is_empty()
            && target.row["updatedAt"] == thread["updatedAt"]
            && target.row["modelSelection"] == thread["modelSelection"]
            && plan.sent_run(target.detail).is_some_and(|r| {
                r["threadId"] == self.thread
                    && r["modelSelection"] == self.selection()
                    && r["providerInstanceId"] == self.provider
            })
    }

    pub(in crate::commands) fn plan_send_new(
        &self,
        ctx: &Context,
        key: Key,
        mods: Modifiers,
    ) -> Option<Plan> {
        let origin = self.send_new_origin(ctx, Some((key, mods)))?;
        let (destination, before) = self.send_new_destination(ctx)?;
        (self.jobs.current_revision() == Some(before)).then(|| Plan {
            origin,
            destination,
            before,
            runs: rows(&self.detail, "runs").len(),
            message: None,
            serial: None,
            committed: None,
            issued: Instant::now(),
        })
    }

    // Called before the existing Send is submitted. Capture only the ID
    // generated by send_message, never prompt, attachment or account data.
    pub(crate) fn bind_send_new(&mut self, fields: &Value) {
        let Some(plan) = &mut self.commands.send_new else {
            return;
        };
        let message = s(fields, "messageId");
        if plan.message.is_some()
            || plan.serial.is_some()
            || fields["type"] != "message.dispatch"
            || fields["threadId"] != self.thread
            || message.trim().is_empty()
        {
            self.commands.send_new = None;
        } else {
            plan.message = Some(message.to_owned());
        }
    }

    // Bind the actual serial only after perform. An empty draft, /side,
    // invalid provider or any other refusal leaves no reusable request.
    pub(in crate::commands) fn issue_send_new(&mut self) {
        if let Some(plan) = &mut self.commands.send_new {
            if plan.message.is_some()
                && plan.serial.is_none()
                && self.sending.is_some()
                && self.jobs.busy(Job::Send)
            {
                plan.serial = Some(self.jobs.last_issued());
            } else {
                self.commands.send_new = None;
            }
        }
    }

    pub(crate) fn confirm_send_new(&mut self, reply: &Reply, archive_fence: u64) -> Option<Plan> {
        let plan = self.commands.send_new.take()?;
        let data = reply.result.as_ref().ok()?;
        let message = plan.message.as_deref()?;
        if reply.serial != plan.serial?
            || reply.serial <= archive_fence
            || reply.generation != self.generation
            || self.sending.as_ref()?.0 != self.thread
            || data.get("threadId").is_some_and(|id| id != &self.thread)
            || data.get("messageId").is_some_and(|id| id != message)
            || data
                .as_object()?
                .keys()
                .any(|k| !matches!(k.as_str(), "sequence" | "threadId" | "messageId"))
        {
            return None;
        }
        plan.confirm(data["sequence"].as_u64()?)
    }

    pub(in crate::commands) fn observe_send_new(&mut self, ctx: &Context) {
        let Some(plan) = self.commands.send_new.take() else {
            return;
        };
        if plan.issued.elapsed() >= Duration::from_secs(5)
            || !self.draft.text.is_empty()
            || !self.draft.attachments.is_empty()
            || self.send_new_origin(ctx, None) != Some(plan.origin)
        {
            return;
        }
        let Some(sequence) = plan.committed else {
            if self.jobs.busy(Job::Send) && self.sending.is_some() {
                self.commands.send_new = Some(plan);
            }
            return;
        };
        // Wait only for the normal subscription. A late UI input cancels even
        // on the very pass in which receive() delivered a successful receipt.
        let revision = self.shell["snapshotSequence"].as_u64();
        if self.pending_sync
            || self.jobs.busy(Job::Shell)
            || self.jobs.busy(Job::Thread)
            || revision.is_none_or(|rev| rev < sequence)
            || self.jobs.current_revision() != revision
        {
            self.commands.send_new = Some(plan);
            return;
        }
        if self.sending.is_none()
            && !self.queue.has_local_input()
            && self.send_new_published(&plan)
            && let Some((destination, _)) = self.send_new_destination(ctx)
            && destination == plan.destination
        {
            self.create(self.project.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_raw_chord_can_request_a_launch() {
        let mods = Modifiers::COMMAND | Modifiers::ALT;
        let press = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        };
        let chord = Some((Key::Enter, mods));
        assert!(uninterrupted(std::slice::from_ref(&press), chord));
        assert!(!uninterrupted(&[], chord));
        assert!(!uninterrupted(std::slice::from_ref(&press), None));
        assert!(!uninterrupted(
            std::slice::from_ref(&press),
            Some((Key::Enter, mods | Modifiers::SHIFT))
        ));
        for mixed in [
            press.clone(),
            Event::Paste("x".into()),
            Event::Ime(egui::ImeEvent::Commit("한".into())),
            Event::WindowFocused(false),
        ] {
            assert!(!uninterrupted(&[press.clone(), mixed.clone()], chord));
            assert!(!uninterrupted(&[mixed, press.clone()], chord));
        }
    }

    fn plan() -> Plan {
        Plan {
            origin: Id::NULL,
            destination: Id::NULL,
            before: 10,
            runs: 1,
            message: Some("fixture".into()),
            serial: Some(9),
            committed: None,
            issued: Instant::now(),
        }
    }

    #[test]
    fn receipt_alone_cannot_claim_another_dispatch() {
        use serde_json::json;
        let snapshot = json!({"runs":[
            {"id":"old","userMessageId":"earlier"},
            {"id":"new","userMessageId":"fixture"}
        ]});
        let mut ticket = plan().confirm(11).unwrap();
        assert_eq!(ticket.sent_run(&snapshot).unwrap()["id"], "new");
        for (path, value) in [
            ("/runs/1/userMessageId", json!("other")),
            ("/runs/1/userMessageId", Value::Null),
            ("/runs/0/userMessageId", json!("fixture")),
            ("/runs/0/id", json!("new")),
            ("/runs/1/id", Value::Null),
            ("/runs", json!([])),
        ] {
            let mut changed = snapshot.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(ticket.sent_run(&changed).is_none(), "{path}");
        }
        ticket.message = None;
        assert!(ticket.sent_run(&snapshot).is_none());
    }

    #[test]
    fn a_launch_receipt_must_advance_the_original_snapshot_once() {
        assert!(plan().confirm(9).is_none());
        assert!(plan().confirm(10).is_none());
        let confirmed = plan().confirm(11).unwrap();
        assert_eq!(confirmed.committed, Some(11));
        assert!(confirmed.confirm(12).is_none());
    }
}
