//! Alt/Option+Up opens the existing inline editor. It never borrows the
//! composer draft, changes a turn, or issues a request.
use super::*;
use egui::{Context, Event, Id};

struct Latest<'a> {
    run: &'a str,
    message: &'a str,
    updated: &'a str,
    text: &'a str,
}

impl Latest<'_> {
    fn key(&self, owner: Id) -> Id {
        owner.with((self.run, self.message, self.updated))
    }
}

type TailRow<'a> = ((u64, u64), &'a Value, Option<&'a Value>);

// Observe the same rows that queue_list already looks up. The TS client
// excludes notifications and delegated completions, sorts stably, then
// checks ONLY the tail. A guest or missing tail never selects an older row.
#[derive(Default)]
pub(super) struct Tail<'a> {
    last: Option<TailRow<'a>>,
    invalid: bool,
}

impl<'a> Tail<'a> {
    pub(super) fn observe(&mut self, run: &'a Value, message: Option<&'a Value>) {
        if run["status"] != "queued"
            || message.is_some_and(|m| {
                m.get("delegatedCompletion").is_some() || m.get("notification").is_some()
            })
        {
            return;
        }
        let Some(order) = run["ordinal"].as_u64() else {
            self.invalid = true;
            return;
        };
        let rank = if run["queuePosition"].is_null() {
            (order, order)
        } else if let Some(p) = run["queuePosition"].as_u64() {
            (p, order)
        } else {
            self.invalid = true;
            return;
        };
        if self.last.is_none_or(|(max, _, _)| rank >= max) {
            self.last = Some((rank, run, message));
        }
    }

    fn editable(self, thread: &str) -> Option<Latest<'a>> {
        let (_, run, message) = self.last?;
        let message = message?;
        let id = run["id"].as_str()?;
        let key = message["id"].as_str()?;
        let updated = message["updatedAt"].as_str()?;
        if self.invalid
            || thread.trim().is_empty()
            || id.trim().is_empty()
            || key.trim().is_empty()
            || updated.trim().is_empty()
            || run["threadId"] != thread
            || message["threadId"] != thread
            || run["userMessageId"] != key
            || message["runId"] != id
            || message["role"] != "user"
            || message["createdBy"] != "user"
            || message["streaming"] != false
            || message["context"].get("guest").is_some()
            || !run["completedAt"].is_null()
        {
            return None;
        }
        Some(Latest {
            run: id,
            message: key,
            updated,
            text: message["text"].as_str()?,
        })
    }

    pub(super) fn stamp(self, owner: Option<Id>, thread: &str) -> Option<Id> {
        Some(self.editable(thread)?.key(owner?))
    }
}

// Only an explicit key press needs a second look at the projection, after
// sidebar actions. Duplicate IDs could otherwise focus multiple editors.
fn confirmed(detail: &Value, thread: &str, owner: Id, wanted: Id) -> Option<(String, String)> {
    let mut tail = Tail::default();
    let runs = rows(detail, "runs");
    let messages = rows(detail, "messages");
    for r in runs.iter().filter(|r| r["status"] == "queued") {
        let mut source = messages.iter().filter(|m| m["id"] == r["userMessageId"]);
        tail.observe(r, source.next());
        if source.next().is_some() {
            return None;
        }
    }
    let selected = tail.editable(thread)?;
    if selected.key(owner) != wanted
        || runs
            .iter()
            .filter(|r| r["id"] == selected.run || r["userMessageId"] == selected.message)
            .count()
            != 1
    {
        return None;
    }
    Some((selected.run.to_owned(), selected.text.to_owned()))
}

fn at_start(ctx: &Context, id: Id) -> bool {
    ctx.memory(|m| m.has_focus(id) && m.top_modal_layer().is_none())
        && !egui::Popup::is_any_open(ctx)
        && egui::TextEdit::load_state(ctx, id)
            .and_then(|s| s.cursor.char_range())
            .is_some_and(|r| r.primary.index == 0 && r.secondary.index == 0)
}

#[derive(Default)]
pub(super) struct EditShortcut {
    seen: Option<(u64, Id)>,
    pressed: Option<(u64, Id)>,
}

impl EditShortcut {
    pub(super) fn observe(&mut self, pass: u64, key: Option<Id>) {
        self.seen = key.map(|k| (pass, k));
    }
    fn request(&mut self, pass: u64, repeat: bool) -> bool {
        let Some((seen, key)) = self.seen else {
            return false;
        };
        if seen.checked_add(1) != Some(pass) {
            return false;
        }
        if !repeat {
            self.pressed = Some((pass, key));
        }
        true
    }
    fn take(&mut self, pass: u64) -> Option<Id> {
        self.pressed
            .take()
            .filter(|(issued, _)| *issued == pass)
            .map(|(_, key)| key)
    }
}

impl App {
    pub(crate) fn request_queued_edit(&mut self, ctx: &Context, repeat: bool) -> bool {
        if !self.commands.composer_focus
            || !at_start(ctx, composer_id(&self.thread))
            || !ctx.input(|i| {
                i.focused
                    && !i.pointer.any_down()
                    && i.events.iter().all(|e| {
                        matches!(
                            e,
                            Event::Key { .. } | Event::PointerMoved(_) | Event::MouseMoved(_)
                        )
                    })
            })
        {
            return false;
        }
        self.queue
            .shortcut
            .request(ctx.cumulative_pass_nr(), repeat)
    }

    pub(super) fn queue_edit_owner(&self) -> Option<Id> {
        if !self.commands.composer_focus
            || self.queue.editing.is_some()
            || self.composer_covered()
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.find
            || self.commands.ime_active()
            || self.sending.is_some()
            || self.stash_open
            || self.rename.is_some()
            || self.voice.busy()
            || self.permission_pending()
            || [Job::Mutate, Job::Create, Job::Attachment]
                .into_iter()
                .any(|job| self.jobs.busy(job))
            || self.guest.dialog_open()
            || self.tools.review.dialog_open()
            || self.inbox.tag_dialog_open()
        {
            return None;
        }
        let target = self.command_target()?;
        let project = self.settings.ready_checkout(&target)?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock) {
            return None;
        }
        Some(Id::new((
            target.env,
            target.project,
            target.thread,
            self.generation,
            s(project, "workspaceRoot"),
            s(&self.detail["thread"], "worktreePath"),
            clock,
        )))
    }

    pub(super) fn begin_queue_frame(&mut self, ctx: &Context) -> bool {
        let Some(wanted) = self.queue.shortcut.take(ctx.cumulative_pass_nr()) else {
            return false;
        };
        if at_start(ctx, composer_id(&self.thread))
            && !self.awaiting_composer_reply()
            && let Some(owner) = self.queue_edit_owner()
            && let Some(edit) = confirmed(&self.detail, &self.thread, owner, wanted)
        {
            self.queue.editing = Some(edit);
            self.focus = false;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests;
