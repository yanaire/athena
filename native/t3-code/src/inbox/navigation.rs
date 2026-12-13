//! Keyboard-only navigation. The palette and send-and-advance keep their
//! existing routes. Never treat archived or outstanding search results as a
//! live thread list.
use super::{App, Context, Inbox, Job, Value, clock, rows, s};
use crate::{app::ThreadTarget, panels::Panel};
use egui::{Event, Id};

pub(crate) fn handles(command: &str) -> bool {
    matches!(command, "thread.next" | "thread.previous") || command.starts_with("thread.jump.")
}

fn destination<'a>(list: &[&'a Value], current: &str, command: &str) -> Option<&'a Value> {
    let position = || list.iter().position(|row| row["id"] == current);
    let index = match command {
        "thread.next" if current.is_empty() => 0,
        "thread.previous" if current.is_empty() => list.len().checked_sub(1)?,
        "thread.next" => position()? + 1,
        "thread.previous" => position()?.checked_sub(1)?,
        _ => match command.strip_prefix("thread.jump.")?.as_bytes() {
            [n @ b'1'..=b'9'] => usize::from(n - b'1'),
            _ => return None,
        },
    };
    list.get(index).copied().filter(|row| row["id"] != current)
}

// Record only an opaque, constant-space checksum, not titles or message
// bodies. A shell refresh can run between painting the list and shortcuts.
fn append(order: Id, t: &Value) -> Id {
    order.with((s(t, "environmentId"), s(t, "projectId"), s(t, "id")))
}

pub(super) struct Frame {
    pass: u64,
    visit: Id,
    order: Id,
}

impl Frame {
    pub(super) fn note(&mut self, row: &Value) {
        self.order = append(self.order, row);
    }
}

impl Inbox {
    pub(crate) fn sidebar_rows<'a>(
        &self,
        threads: &'a [Value],
        archived: bool,
        query: &str,
        now: i64,
    ) -> Vec<&'a Value> {
        let mut visible = threads
            .iter()
            .filter(|t| self.visible(t, archived, query, now))
            .collect::<Vec<_>>();
        if archived {
            Self::sort_archive(&mut visible);
        } else if query.is_empty() {
            self.sort(&mut visible, now);
        }
        visible
    }

    fn keyboard_rows<'a>(&self, shell: &'a Value, grouped: bool, now: i64) -> Vec<&'a Value> {
        let visible = self.sidebar_rows(rows(shell, "threads"), false, "", now);
        if !grouped {
            return visible;
        }
        rows(shell, "projects")
            .iter()
            .map(|p| s(p, "id"))
            .filter(|id| !self.collapsed.contains(*id))
            .flat_map(|id| {
                visible
                    .iter()
                    .copied()
                    .filter(move |t| t["projectId"] == id)
            })
            .collect()
    }
}

fn leaving(row: &Value) -> bool {
    !row["guestShare"].is_null()
        || matches!(
            s(&row["handoff"], "state"),
            "pending" | "moving" | "departing" | "departed"
        )
}

impl App {
    pub(crate) fn begin_thread_navigation(&mut self, ctx: &Context) -> Option<Id> {
        let pass = ctx.cumulative_pass_nr();
        // A checkout can be replaced while its project id is retained.
        let roots = rows(&self.shell, "projects")
            .iter()
            .fold(Id::NULL, |id, row| {
                id.with((
                    s(row, "id"),
                    s(row, "environmentId"),
                    s(row, "workspaceRoot"),
                ))
            });
        let visit = Id::new((
            roots,
            self.generation,
            self.jobs.provider_clock(),
            s(&self.config["environment"], "environmentId"),
            &self.project,
            &self.thread,
            self.archived,
            !self.query.trim().is_empty(),
            self.settings.prefs.grouped,
            // With the rail hidden there is no painted order to check.
            self.hidden.then(|| self.shell["snapshotSequence"].as_u64()),
        ));
        let old = self.inbox.navigation.replace(Frame {
            pass,
            visit,
            order: Id::NULL,
        })?;
        (old.pass.checked_add(1) == Some(pass) && old.visit == visit).then_some(old.order)
    }

    pub(crate) fn thread_navigation_owns_keys(&self, ctx: &Context) -> bool {
        // An inline tool may leave the composer focused. It still owns
        // Enter, but the switch below must wait until the tool closes.
        (self.tools.panel == Panel::None || self.commands.composer_focus)
            && self.tools.panel != Panel::Device
            && !(self.tools.panel == Panel::Terminal && self.tools.terminals.focused)
            && !(self.tools.panel == Panel::Browser && self.tools.browser.focused)
            && !self.forge.open()
            && !self.commands.find
            && !self.commands.search_focus
            && !self.stash_open
            && !self.guest.dialog_open()
            && !self.inbox.tag_dialog_open()
            && !self.tools.review.dialog_open()
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| {
                m.top_modal_layer().is_none()
                    && (m.focused().is_none() || self.commands.composer_focus)
            })
    }

    pub(super) fn thread_navigation_blocked(&self) -> bool {
        self.tools.dirty()
            || self.tools.panel != Panel::None
            || self.sending.is_some()
            || self.voice.busy()
            || self.permission_pending()
            || self.queue.has_local_input()
            || self.related.has_local_input()
            || self.pending_sync
            || self.awaiting_composer_reply()
            || !self.jobs.provider_catalog_ready(self.jobs.provider_clock())
            || [
                Job::Shell,
                Job::Thread,
                Job::Search,
                Job::Focus,
                Job::Open,
                Job::MoveThread,
                Job::Handoff,
                Job::Rewind,
                Job::Fork,
                Job::SideSend,
                Job::Create,
                Job::NewProject,
                Job::UpdateProject,
                Job::GrantFolder,
                Job::Attachment,
                Job::Send,
                Job::Mutate,
                Job::Save,
                Job::Access,
                Job::Setup,
                Job::Guest,
                Job::ApplyPermission,
                Job::Bindings,
                Job::CustomKeys,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
    }

    pub(crate) fn navigate_thread_shortcut(
        &mut self,
        ctx: &Context,
        command: &str,
        previous: Option<Id>,
    ) {
        let Some(previous) = previous else { return };
        if self.archived
            || !self.query.trim().is_empty()
            || self.thread_navigation_blocked()
            || !ctx.input(|i| {
                i.focused
                    && !i.pointer.any_down()
                    && i.raw.dropped_files.is_empty()
                    && i.events.iter().all(|e| {
                        matches!(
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
        if let Some((project, thread)) = self.thread_destination(command, previous) {
            self.switch(project, thread);
        }
    }

    fn thread_destination(&self, command: &str, previous: Id) -> Option<(String, String)> {
        let list = self
            .inbox
            .keyboard_rows(&self.shell, self.settings.prefs.grouped, clock());
        if !self.hidden && list.iter().copied().fold(Id::NULL, append) != previous {
            return None;
        }
        let row = destination(&list, &self.thread, command)?;
        self.validated_destination(row)
    }

    pub(super) fn validated_destination(&self, row: &Value) -> Option<(String, String)> {
        let scope = ThreadTarget {
            env: s(&self.config["environment"], "environmentId"),
            project: &self.project,
            thread: "",
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row: &Value::Null,
        };
        self.shell["snapshotSequence"].as_u64()?;
        if self.thread.is_empty() {
            self.settings.ready_checkout(&scope)?;
        } else {
            let active = self.command_target()?;
            self.settings.ready_checkout(&active)?;
            if leaving(active.row) || leaving(&active.detail["thread"]) {
                return None;
            }
        }
        let thread = s(row, "id");
        let project = s(row, "projectId");
        if thread.trim().is_empty()
            || thread != thread.trim()
            || project != project.trim()
            || leaving(row)
            || row.get("environmentId").is_some_and(|id| id != scope.env)
            || rows(&self.shell, "threads")
                .iter()
                .filter(|t| t["id"] == thread)
                .count()
                != 1
        {
            return None;
        }
        ThreadTarget { project, ..scope }.resolve_project()?;
        Some((project.to_owned(), thread.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn moves_stay_inside_the_visible_list_and_jumps_are_one_based() {
        let a = json!({"id":"a"});
        let b = json!({"id":"b"});
        let list = [&a, &b];
        for (current, command, expected) in [
            ("", "thread.next", Some(&a)),
            ("", "thread.previous", Some(&b)),
            ("a", "thread.next", Some(&b)),
            ("b", "thread.previous", Some(&a)),
            ("a", "thread.previous", None),
            ("b", "thread.next", None),
            ("missing", "thread.next", None),
            ("missing", "thread.previous", None),
            ("missing", "thread.jump.1", Some(&a)),
            ("a", "thread.jump.2", Some(&b)),
            ("a", "thread.jump.1", None),
            ("b", "thread.jump.0", None),
            ("b", "thread.jump.01", None),
            ("a", "thread.jump.9", None),
        ] {
            assert_eq!(destination(&list, current, command), expected);
        }
        assert_eq!(destination(&[], "", "thread.previous"), None);
        assert_eq!(destination(&[&a; 10], "b", "thread.jump.9"), Some(&a));
        assert_eq!(destination(&[&a; 10], "b", "thread.jump.10"), None);
    }

    #[test]
    fn grouped_pins_and_collapsed_projects_match_the_native_list() {
        let shell = json!({"projects":[{"id":"z"},{"id":"a"}],"threads":[
            {"projectId":"z","id":"child","lineage":{"relationshipToParent":"subagent"}},
            {"projectId":"z","id":"old","archivedAt":"old"},
            {"projectId":"z","id":"normal","tags":["blue"]},
            {"projectId":"a","id":"first","pinnedAt":"yes","pinOrderKey":"A","tags":["blue"]},
            {"projectId":"z","id":"second","pinnedAt":"yes","pinOrderKey":"B"}
        ]});
        let mut inbox = Inbox::default();
        let ids = |inbox: &Inbox, grouped| {
            inbox
                .keyboard_rows(&shell, grouped, 0)
                .into_iter()
                .map(|row| s(row, "id"))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&inbox, false), ["first", "second", "normal"]);
        assert_eq!(ids(&inbox, true), ["second", "normal", "first"]);
        inbox.collapsed.insert("z".into());
        assert_eq!(ids(&inbox, true), ["first"]);
        inbox.filter = "blue".into();
        assert_eq!(ids(&inbox, false), ["first", "normal"]);
        assert_eq!(ids(&inbox, true), ["first"]);
    }
}
