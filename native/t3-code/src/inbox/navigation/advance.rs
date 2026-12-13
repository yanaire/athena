//! Sending may reorder the list. Capture only the identities visible *before*
//! dispatch, not the content of the outgoing message. Never wrap; at the end
//! stay here rather than silently creating an additional persisted thread.
use super::*;

pub(crate) struct Advance {
    origin: Id,
    before: u64,
    committed: Option<u64>,
    issued: std::time::Instant,
    next: Vec<Card>,
}

#[derive(PartialEq, Eq, Debug)]
struct Card {
    project: String,
    thread: String,
    instance: Id,
}

impl Advance {
    pub(crate) fn confirm(mut self, sequence: Option<u64>) -> Option<Self> {
        self.committed = Some(sequence.filter(|value| *value > self.before)?);
        Some(self)
    }
}

fn eligible(row: &Value, now: i64) -> bool {
    row["settledOverride"] != "settled"
        && !awareness::snoozed(row, now)
        && row["archivedAt"].is_null()
        && row["deletedAt"].is_null()
        && !leaving(row)
}

fn card(row: &Value, shell: &Value) -> Option<Card> {
    let project = s(row, "projectId");
    let thread = s(row, "id");
    if thread.trim().is_empty() || project.trim().is_empty() {
        return None;
    }
    let mut projects = rows(shell, "projects")
        .iter()
        .filter(|p| p["id"] == project);
    let root = s(projects.next()?, "workspaceRoot");
    if root.trim().is_empty() || projects.next().is_some() {
        return None;
    }
    Some(Card {
        project: project.to_owned(),
        thread: thread.to_owned(),
        instance: Id::new((
            root,
            s(row, "createdAt"),
            s(row, "providerInstanceId"),
            s(row, "environmentId"),
        )),
    })
}

fn frequencies(shell: &Value) -> HashMap<&str, usize> {
    let mut counts = HashMap::new();
    for t in rows(shell, "threads") {
        *counts.entry(s(t, "id")).or_default() += 1;
    }
    counts
}

fn capture(list: &[&Value], shell: &Value, source: &str, last: Id, now: i64) -> Vec<Card> {
    if source.is_empty() || list.iter().copied().fold(Id::NULL, append) != last {
        return vec![];
    }
    let Some(begin) = list.iter().position(|row| row["id"] == source) else {
        return vec![];
    };
    if list[begin + 1..].iter().any(|row| row["id"] == source) {
        return vec![];
    }
    let counts = frequencies(shell);
    list[begin + 1..]
        .iter()
        .filter(|t| counts.get(s(t, "id")) == Some(&1) && eligible(t, now))
        .filter_map(|t| card(t, shell))
        .collect()
}

fn remaining<'a>(plan: &[Card], list: &[&'a Value], shell: &Value, now: i64) -> Option<&'a Value> {
    let mut visible: HashMap<&str, Option<&Value>> = HashMap::new();
    for &t in list {
        visible
            .entry(s(t, "id"))
            .and_modify(|v| *v = None)
            .or_insert(Some(t));
    }
    let counts = frequencies(shell);
    for slot in plan {
        let Some(found) = visible.get(slot.thread.as_str()) else {
            continue;
        };
        let t = (*found)?;
        // A removed, settled or newly delayed card can be skipped. A recycled
        // identifier, changed checkout, or ambiguous owner retires the plan.
        if counts.get(slot.thread.as_str()) != Some(&1) || card(t, shell)? != *slot {
            return None;
        }
        if eligible(t, now) {
            return Some(t);
        }
    }
    None
}

impl App {
    fn advance_origin(&self) -> Option<Id> {
        if self.tools.dirty()
            || self.tools.panel != Panel::None
            || self.permission_pending()
            || self.voice.busy()
            || self.queue.has_local_input()
            || self.related.has_local_input()
            || self.awaiting_composer_reply()
            || !self.jobs.provider_catalog_ready(self.jobs.provider_clock())
            || self.hidden
            || self.archived
            || !self.query.trim().is_empty()
            || self.composer_covered()
            || self.commands.find
            || self.commands.palette
            || self.commands.picker.open()
            || self.forge.open()
            || self.stash_open
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.rename.is_some()
        {
            return None;
        }
        let active = self.command_target()?;
        self.settings.ready_checkout(&active)?;
        let source = card(active.row, &self.shell)?;
        if leaving(active.row) || leaving(&self.detail["thread"]) {
            return None;
        }
        Some(Id::new((
            active.env,
            self.generation,
            self.jobs.provider_clock(),
            source.instance,
            source.project,
            source.thread,
            self.settings.prefs.grouped,
        )))
    }

    pub(crate) fn plan_advance(&self, previous: Option<Id>) -> Option<Advance> {
        if self.thread_navigation_blocked() {
            return None;
        }
        let order = previous?;
        let before = self.shell["snapshotSequence"].as_u64()?;
        if self.jobs.current_revision() != Some(before) {
            return None;
        }
        let origin = self.advance_origin()?;
        let now = clock();
        let next = capture(
            &self.advance_rows(now),
            &self.shell,
            &self.thread,
            order,
            now,
        );
        (!next.is_empty()).then(|| Advance {
            origin,
            next,
            before,
            committed: None,
            issued: std::time::Instant::now(),
        })
    }

    // Published revisions and successful command receipts can arrive in either
    // order. Let the normal subscription catch up, without scheduling reads.
    pub(crate) fn observe_advance(&mut self, ctx: &Context) {
        let Some((serial, plan)) = self.commands.advance.take() else {
            return;
        };
        if plan.issued.elapsed() >= std::time::Duration::from_secs(5)
            || self.advance_origin() != Some(plan.origin)
            || !self.draft.text.is_empty()
            || !self.draft.attachments.is_empty()
            || !self.thread_navigation_owns_keys(ctx)
            || ctx.input(|i| {
                !i.focused
                    || i.pointer.any_down()
                    || !i.raw.dropped_files.is_empty()
                    || i.raw.events.iter().any(|e| {
                        !matches!(
                            e,
                            Event::Key { pressed: false, .. }
                                | Event::PointerMoved(_)
                                | Event::MouseMoved(_)
                        )
                    })
            })
        {
            return;
        }
        let Some(sequence) = plan.committed else {
            if self.jobs.busy(Job::Send) && self.sending.is_some() {
                self.commands.advance = Some((serial, plan));
            }
            return;
        };
        let revision = self.shell["snapshotSequence"].as_u64();
        if self.pending_sync
            || self.jobs.busy(Job::Shell)
            || self.jobs.busy(Job::Thread)
            || revision.is_none_or(|current| current < sequence)
            || self.jobs.current_revision() != revision
        {
            self.commands.advance = Some((serial, plan));
            return;
        }
        if self.thread_navigation_blocked() {
            return;
        }
        let now = clock();
        let list = self.advance_rows(now);
        if let Some(row) = remaining(&plan.next, &list, &self.shell, now)
            && let Some((project, thread)) = self.validated_destination(row)
        {
            self.switch(project, thread);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({"projects":[{"id":"p","workspaceRoot":"/demo"}],"threads":[
             {"id":"a","projectId":"p"},{"id":"b","projectId":"p"},
             {"id":"c","projectId":"p"},{"id":"d","projectId":"p","createdAt":"old","providerInstanceId":"primary","archivedAt":null}]})
    }
    fn snap(shell: &Value, series: &[usize], from: &str) -> Vec<Card> {
        let list = series
            .iter()
            .map(|n| &shell["threads"][*n])
            .collect::<Vec<_>>();
        let order = list.iter().copied().fold(Id::NULL, append);
        capture(&list, shell, from, order, 0)
    }
    fn next<'a>(plan: &[Card], shell: &'a Value) -> Option<&'a str> {
        let items = rows(shell, "threads").iter().collect::<Vec<_>>();
        remaining(plan, &items, shell, 0).map(|t| s(t, "id"))
    }

    #[test]
    fn a_receipt_must_be_newer_than_the_painted_sidebar() {
        let pending = || Advance {
            origin: Id::NULL,
            before: 10,
            committed: None,
            issued: std::time::Instant::now(),
            next: vec![],
        };
        for receipt in [None, Some(0), Some(9), Some(10)] {
            assert!(pending().confirm(receipt).is_none());
        }
        assert_eq!(pending().confirm(Some(12)).unwrap().committed, Some(12));
    }

    #[test]
    fn a_sent_card_cannot_retarget_its_follow_up_by_reordering_the_list() {
        let mut shell = fixture();
        let plan = snap(&shell, &[1, 0, 3, 2], "a");
        assert_eq!(next(&plan, &shell), Some("d"));
        shell["threads"][3]["settledOverride"] = json!("settled");
        assert_eq!(next(&plan, &shell), Some("c"));
        shell["threads"][2]["deletedAt"] = json!("now");
        assert_eq!(next(&plan, &shell), None);
        assert!(snap(&shell, &[0, 1], "b").is_empty());
        assert!(snap(&shell, &[2, 3], "a").is_empty());
        assert!(snap(&shell, &[0, 1, 0], "a").is_empty());
    }

    #[test]
    fn advance_tickets_exclude_hidden_parked_and_replaced_destinations() {
        let mut shell = fixture();
        shell["threads"][1]["settledOverride"] = json!("settled");
        let plan = snap(&shell, &[0, 1, 3], "a");
        shell["threads"][1]["settledOverride"] = Value::Null;
        assert_eq!(next(&plan, &shell), Some("d"));
        for (path, value) in [
            ("/projects/0/workspaceRoot", "/replacement"),
            ("/threads/3/createdAt", "other"),
            ("/threads/3/providerInstanceId", "other"),
            ("/threads/1/id", "d"),
            ("/threads/3/archivedAt", "today"),
        ] {
            let mut changed = shell.clone();
            *changed.pointer_mut(path).unwrap() = json!(value);
            assert_eq!(next(&plan, &changed), None, "{path}");
        }
        let list = rows(&shell, "threads").iter().collect::<Vec<_>>();
        assert!(capture(&list, &shell, "a", Id::NULL, 0).is_empty());
        shell["threads"][1]["snoozedUntil"] = json!("2027-01-01T00:00:00Z");
        assert_eq!(next(&snap(&shell, &[0, 1, 3], "a"), &shell), Some("d"));
    }
}
