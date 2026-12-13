//! Shared sidebar order for keyboard navigation and send-and-next.
//! Never treat archived or outstanding search results as a
//! live thread list.
use super::{App, Context, Inbox, Job, Value, clock, rows, s};
use crate::{app::ThreadTarget, panels::Panel};
use egui::{Event, Id};
use std::{cmp::Reverse, collections::HashMap};
use t3_server::awareness;

mod advance;
pub(crate) use advance::Advance;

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

#[derive(Clone, Copy)]
struct Hold {
    mods: egui::Modifiers,
    // After a synthetic paste or a blur, wait for an actual modifier
    // change, even if the integration forgot to deliver key-up.
    deadline: Option<f64>,
}

impl Hold {
    fn read(ctx: &Context, old: Option<Self>) -> Option<Self> {
        let (mods, now, reset) = ctx.input(|i| {
            (
                i.modifiers,
                i.time,
                !i.focused
                    || i.events
                        .iter()
                        .any(|e| matches!(e, Event::Paste(_) | Event::WindowFocused(_))),
            )
        });
        if mods.is_none() {
            return None;
        }
        let deadline = if reset {
            None
        } else if let Some(previous) = old.filter(|h| h.mods == mods) {
            previous.deadline
        } else {
            Some(now + 0.200)
        };
        if let Some(at) = deadline
            && now < at
        {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(at - now));
        }
        Some(Self { mods, deadline })
    }
}

pub(super) struct Frame {
    pass: u64,
    visit: Id,
    order: Id,
    hold: Option<Hold>,
    hints: Vec<(Id, egui::KeyboardShortcut)>,
}

impl Frame {
    pub(super) fn hint(&self, ctx: &Context) -> Option<egui::KeyboardShortcut> {
        if self.hints.is_empty() || self.pass != ctx.cumulative_pass_nr() {
            return None;
        }
        self.hints
            .iter()
            .find(|(prefix, _)| *prefix == self.order)
            .map(|(_, key)| *key)
    }

    pub(super) fn note(&mut self, row: &Value) {
        self.order = append(self.order, row);
    }
}

// Both pins and the Settled shelf can appear outside a folded project.
// Never promote an orphan, duplicate or inactive checkout.
pub(super) fn take_scoped<'a>(
    visible: &mut Vec<&'a Value>,
    shell: &Value,
    env: &str,
    candidate: impl Fn(&Value) -> bool,
) -> Vec<&'a Value> {
    let mut counts = HashMap::new();
    for t in visible.iter().filter(|t| candidate(t)) {
        counts.insert(s(t, "id"), 0usize);
    }
    if counts.is_empty() {
        return Vec::new();
    }
    for t in rows(shell, "threads") {
        if let Some(count) = counts.get_mut(s(t, "id")) {
            *count += 1;
        }
    }
    let mut selected = Vec::new();
    let mut projects = HashMap::new();
    visible.retain(|&t| {
        let thread = s(t, "id");
        let project = s(t, "projectId");
        let eligible = counts.get(thread) == Some(&1)
            && !thread.trim().is_empty()
            && thread == thread.trim()
            && project == project.trim()
            && t.get("environmentId").is_none_or(|id| id == env)
            && *projects.entry(project).or_insert_with(|| {
                ThreadTarget {
                    env,
                    project,
                    thread,
                    generation: 0,
                    shell,
                    detail: &Value::Null,
                    row: t,
                }
                .resolve_project()
                .is_some()
            });
        if eligible {
            selected.push(t);
        }
        !eligible
    });
    selected
}

fn take_pins<'a>(
    visible: &mut Vec<&'a Value>,
    shell: &Value,
    env: &str,
    now: i64,
) -> Vec<&'a Value> {
    let mut pins = take_scoped(visible, shell, env, |t| {
        !s(t, "pinnedAt").trim().is_empty() && !awareness::snoozed(t, now) && !awareness::settled(t)
    });
    // client-runtime/threadSort.ts: explicit keys first. A normal native
    // Pin has no key, so use the creation time, not shell arrival order.
    pins.sort_by_cached_key(|&t| {
        let key = t["pinOrderKey"].as_str();
        let created = if key.is_none() {
            awareness::time(t, "createdAt").unwrap_or(0)
        } else {
            0
        };
        (
            key.is_none(),
            key,
            Reverse(created),
            s(t, "id"),
            s(t, "environmentId"),
        )
    });
    pins
}

impl Inbox {
    pub(crate) fn sidebar_rows<'a>(
        &self,
        threads: &'a [Value],
        archived: bool,
        query: &str,
        now: i64,
        shell: &Value,
        env: &str,
    ) -> (Vec<&'a Value>, usize) {
        let mut visible = threads
            .iter()
            .filter(|t| self.visible(t, archived, query, now))
            .collect::<Vec<_>>();
        let mut pin_count = 0;
        if archived {
            Self::sort_archive(&mut visible);
        } else if query.is_empty() {
            let pins = take_pins(&mut visible, shell, env, now);
            self.sort(&mut visible, now);
            pin_count = pins.len();
            visible.splice(..0, pins);
        }
        (visible, pin_count)
    }

    fn keyboard_rows<'a>(
        &self,
        shell: &'a Value,
        env: &str,
        grouped: bool,
        now: i64,
        preview: Option<super::folder::Preview>,
    ) -> Vec<&'a Value> {
        let (mut visible, pin_count) =
            self.sidebar_rows(rows(shell, "threads"), false, "", now, shell, env);
        let shelf = self.take_settled(&mut visible, shell, env, preview);
        if grouped {
            let (pins, local) = visible.split_at(pin_count);
            let grouped = rows(shell, "projects")
                .iter()
                .flat_map(|project| self.folder(project, local, preview, false).shown);
            visible = pins.iter().copied().chain(grouped).collect();
        }
        if let Some(shelf) = shelf {
            visible.extend(shelf.shown());
        }
        visible
    }
}

pub(super) fn leaving(row: &Value) -> bool {
    !row["guestShare"].is_null()
        || matches!(
            s(&row["handoff"], "state"),
            "pending" | "moving" | "departing" | "departed"
        )
}

impl App {
    fn sidebar_hints(
        &self,
        ctx: &Context,
        hold: Option<Hold>,
    ) -> Vec<(Id, egui::KeyboardShortcut)> {
        let mut hints = Vec::new();
        let Some(Hold {
            mods,
            deadline: Some(at),
        }) = hold
        else {
            return hints;
        };
        if ctx.input(|i| {
            i.time < at
                || i.pointer.any_down()
                || !i.raw.dropped_files.is_empty()
                || i.events.iter().any(|e| {
                    !matches!(
                        e,
                        Event::Key { pressed: false, .. }
                            | Event::PointerMoved(_)
                            | Event::MouseMoved(_)
                    )
                })
        }) || self.thread_navigation_blocked()
        {
            return hints;
        }
        let Some(keys) = self.thread_jump_keys(ctx, mods) else {
            return hints;
        };
        // Bind each label to the same prefix checksum as Frame::note. Hidden
        // rows never count; an unavailable slot never lends its key to a sibling.
        let mut prefix = Id::NULL;
        for (row, key) in self.advance_rows(clock()).into_iter().zip(keys) {
            prefix = append(prefix, row);
            if let Some(key) = key
                && self.validated_destination(row).is_some()
            {
                hints.push((prefix, key));
            }
        }
        hints
    }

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
        let prior = self
            .inbox
            .navigation
            .as_ref()
            .filter(|old| old.pass.checked_add(1) == Some(pass) && old.visit == visit);
        let hold = if self.hidden
            || self.archived
            || !self.query.trim().is_empty()
            || self.settings.prefs.compact
        {
            None
        } else {
            Hold::read(ctx, prior.and_then(|old| old.hold))
        };
        let hints = self.sidebar_hints(ctx, hold);
        let old = self.inbox.navigation.replace(Frame {
            hold,
            hints,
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

    pub(crate) fn thread_navigation_blocked(&self) -> bool {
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

    fn advance_rows(&self, now: i64) -> Vec<&Value> {
        self.inbox.keyboard_rows(
            &self.shell,
            s(&self.config["environment"], "environmentId"),
            self.settings.prefs.grouped,
            now,
            self.folder_preview(now),
        )
    }

    fn thread_destination(&self, command: &str, previous: Id) -> Option<(String, String)> {
        let list = self.advance_rows(clock());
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
        let shell = json!({"projects":[{"id":"z","workspaceRoot":"/z"},{"id":"a","workspaceRoot":"/a"}],"threads":[
            {"projectId":"z","id":"child","lineage":{"relationshipToParent":"subagent"}},
            {"projectId":"z","id":"old","archivedAt":"old"},
            {"projectId":"z","id":"normal","tags":["blue"]},
            {"projectId":"a","id":"first","pinnedAt":"yes","pinOrderKey":"A","tags":["blue"]},
            {"projectId":"z","id":"second","pinnedAt":"yes","pinOrderKey":"B"}
        ]});
        let mut inbox = Inbox::default();
        let ids = |inbox: &Inbox, grouped| {
            inbox
                .keyboard_rows(&shell, "local", grouped, 0, None)
                .into_iter()
                .map(|row| s(row, "id"))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&inbox, false), ["first", "second", "normal"]);
        assert_eq!(ids(&inbox, true), ["first", "second", "normal"]);
        inbox.collapsed.insert("z".into());
        assert_eq!(ids(&inbox, true), ["first", "second"]);
        inbox.filter = "blue".into();
        assert_eq!(ids(&inbox, false), ["first", "normal"]);
        assert_eq!(ids(&inbox, true), ["first"]);
    }

    #[test]
    fn pin_keys_and_keyless_times_are_stable_across_refreshes() {
        let mut shell = json!({"projects":[{"id":"p","workspaceRoot":"/p"}],"threads":[
            {"projectId":"p","id":"old","pinnedAt":"yes","createdAt":"2020-01-01T00:00:00Z"},
            {"projectId":"p","id":"z","pinnedAt":"yes","pinOrderKey":"g"},
            {"projectId":"p","id":"a","pinnedAt":"yes","pinOrderKey":"g"},
            {"projectId":"p","id":"new","pinnedAt":"yes","pinOrderKey":null,"createdAt":"2020-01-01T08:00:00+07:00"},
            {"projectId":"p","id":"last","pinnedAt":"yes","pinOrderKey":"t"},
            {"projectId":"p","id":"asleep","pinnedAt":"yes","snoozedUntil":"2030-01-01T00:00:00Z"},
            {"projectId":"p","id":"done","pinnedAt":"yes","settledOverride":"settled"},
            {"projectId":"p","id":"foreign","pinnedAt":"yes","environmentId":"other"},
            {"projectId":"missing","id":"orphan","pinnedAt":"yes"}
        ]});
        let mut inbox = Inbox::default();
        inbox.collapsed.insert("p".into());
        for _ in 0..2 {
            let ids = inbox
                .keyboard_rows(&shell, "local", true, 0, None)
                .into_iter()
                .map(|t| s(t, "id"))
                .collect::<Vec<_>>();
            assert_eq!(ids, ["a", "z", "last", "new", "old"]);
            shell["threads"].as_array_mut().unwrap().reverse();
        }
        shell["projects"][0]["archivedAt"] = json!("closed");
        assert!(
            inbox
                .keyboard_rows(&shell, "local", true, 0, None)
                .is_empty()
        );
    }
}
