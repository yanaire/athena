//! The focused live-search editor owns these keys, never global navigation.
//! Keep its highlight separate from the open conversation and menu authority.
use super::{App, Value, rows, s};
use egui::{Context, Event, Id, Key, Response, Ui};

mod projects;

// Presentation only. Never use this marker to accept or activate a result.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Notice {
    Pending(u64),
    Failed,
    Confirmed,
}

#[derive(Default)]
pub(super) struct Search {
    // Read-only provenance can survive opening a hit. A menu mutation cannot.
    source: Option<(Id, u64)>,
    notice: Option<(Id, Notice)>,
    field: Option<(Id, u64)>,
    shown: Option<Id>,
    active: Option<Id>,
    scroll: bool,
    painted: bool,
    pointer: Option<egui::Pos2>,
    moved: bool,
    ready: bool,
    checkouts: std::collections::HashSet<Id>,
    press: Option<(Id, egui::Rect, egui::PointerButton)>,
}

fn key(row: &Value) -> Id {
    Id::new((s(row, "environmentId"), s(row, "projectId"), s(row, "id")))
}

// A display hint only. Include every visible result when checking for
// collisions, even when the other copy is a message-only or read-only hit.
fn single_titles(list: &[projects::Hit], query: &str) -> Vec<bool> {
    let mut seen = std::collections::HashMap::new();
    let mut single = vec![false; list.len()];
    for (i, hit) in list.iter().enumerate() {
        let title = super::title_of(&hit.row).to_lowercase();
        let key: String = title.split_whitespace().collect();
        if let Some(previous) = seen.insert(key, i) {
            single[previous] = false;
        } else {
            single[i] = !hit.receipt_changed
                && !s(&hit.row, "title").trim().is_empty()
                && (hit.local || title.contains(query));
        }
    }
    single
}

impl Search {
    fn failed(&mut self, owner: Id, serial: u64) {
        if self.notice == Some((owner, Notice::Pending(serial))) {
            self.notice = Some((owner, Notice::Failed));
        }
    }

    fn confirmed(&self, serial: Option<u64>) -> Option<(Id, Notice)> {
        match self.notice {
            Some((owner, Notice::Pending(n))) if serial == Some(n) => {
                Some((owner, Notice::Confirmed))
            }
            _ => None,
        }
    }

    fn empty_caption(&mut self, owner: Id, busy: bool, complete: bool) -> Option<&'static str> {
        use crate::locale::tr;
        match self.notice {
            Some((visit, _)) if visit != owner => {
                self.notice = None;
                None
            }
            Some((_, Notice::Pending(_))) if busy => Some(tr(
                "Searching thread messages…",
                "스레드 메시지를 검색하는 중…",
            )),
            Some((_, Notice::Failed)) if !busy => Some(tr(
                "Couldn't search thread messages",
                "스레드 메시지를 검색할 수 없습니다",
            )),
            Some((_, Notice::Confirmed)) if complete && !busy => {
                Some(tr("No threads found", "표시할 대화가 없습니다."))
            }
            // Unissued edits and unverified snapshots are not zero matches.
            _ => None,
        }
    }

    pub(super) fn visit_changed(&mut self) {
        self.notice = None;
        self.field = None;
        self.shown = None;
        self.ready = false;
        self.press = None;
    }

    pub(super) fn paint(&mut self, ui: &Ui, r: &Response, row: &Value) {
        if self.shown.is_none() {
            return;
        }
        let target = key(row);
        // Scrolling under a stationary mouse must not change the next Enter.
        if self.moved
            && !self.scroll
            && r.hovered()
            && !egui::Popup::is_any_open(&r.ctx)
            && self.active != Some(target)
        {
            self.active = Some(target);
            if self.painted {
                r.ctx.request_repaint();
            }
        }
        if self.active == Some(target) && !self.painted {
            self.painted = true;
            if self.scroll {
                r.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
            }
            if ui.is_rect_visible(r.rect) {
                ui.painter().rect_stroke(
                    r.rect.shrink(1.),
                    6,
                    egui::Stroke::new(1.25_f32, crate::theme::accent()),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
}

fn take_key(ctx: &Context, field: Id) -> Option<Key> {
    let focus = ctx.memory(|m| m.focused());
    if !ctx.memory(|m| m.had_focus_last_frame(field)) || focus.is_some_and(|id| id != field) {
        return None;
    }
    let key = ctx.input_mut(|i| {
        if !i.focused {
            return None;
        }
        let mut action = None;
        // Recheck the original input even if another widget already consumed a key.
        // Ime::Enabled alone is not a composition (see begin_keyboard_frame).
        let single = i
            .raw
            .events
            .iter()
            .all(|e| matches!(e, Event::Key { .. } | Event::Ime(egui::ImeEvent::Enabled)))
            && i.raw
                .events
                .iter()
                .filter(|e| matches!(e, Event::Key { pressed: true, .. }))
                .count()
                == 1
            && !i.pointer.any_down()
            && i.raw.dropped_files.is_empty();
        i.events.retain(|e| {
            if let Event::Key {
                key: k @ (Key::ArrowUp | Key::ArrowDown | Key::Enter | Key::Escape),
                pressed: true,
                modifiers,
                repeat,
                ..
            } = e
                && modifiers.is_none()
                && (focus == Some(field) || *k == Key::Escape)
            {
                if single && (!repeat || matches!(k, Key::ArrowUp | Key::ArrowDown)) {
                    action = Some(*k);
                }
                return false;
            }
            true
        });
        action
    })?;
    ctx.memory_mut(|m| {
        m.move_focus(egui::FocusDirection::None);
        // egui clears focus before we see Escape.
        if key == Key::Escape {
            m.request_focus(field);
        }
    });
    Some(key)
}

impl App {
    fn search_scope(&self) -> Id {
        Id::new((
            self.jobs.provider_clock(),
            s(&self.config["environment"], "environmentId"),
            self.query.trim(),
        ))
    }

    fn search_notice_owner(&self, scope: Id) -> Id {
        scope.with((self.generation, &self.project, &self.thread))
    }

    pub(crate) fn begin_search_notice(&mut self) {
        let owner = self.search_notice_owner(self.search_scope());
        self.inbox.search.notice = Some((owner, Notice::Pending(self.jobs.last_issued())));
    }

    pub(crate) fn fail_search_notice(&mut self, serial: u64) {
        let owner = self.search_notice_owner(self.search_scope());
        self.inbox.search.failed(owner, serial);
    }

    pub(super) fn remember_search_reply(&mut self, serial: Option<u64>) {
        self.inbox.search = Search {
            source: serial.map(|n| (self.search_scope(), n)),
            notice: self.inbox.search.confirmed(serial),
            field: self.inbox.search.field,
            checkouts: std::mem::take(&mut self.inbox.search.checkouts),
            ..Default::default()
        };
    }

    fn search_covered(&self, ctx: &Context) -> bool {
        self.commands.ime_active()
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.find
            || self.commands.search_focus
            || self.composer_covered()
            || self.rename.is_some()
            || self.stash_open
            || self.inbox.tag_dialog_open()
            || self.guest.dialog_open()
            || self.tools.review.dialog_open()
            || self.forge.open()
            || self.outputs_sheet_layout(ctx)
            || egui::Popup::is_any_open(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some())
    }

    pub(crate) fn live_search_reply(&self) -> bool {
        self.inbox
            .search
            .source
            .is_some_and(|(owner, _)| owner == self.search_scope())
            && !self.jobs.busy(super::Job::Search)
            && self.results["threads"].is_array()
            && self
                .results
                .get("environmentId")
                .is_none_or(|id| id == s(&self.config["environment"], "environmentId"))
            && self.results["snapshotSequence"]
                .as_u64()
                .zip(self.shell["snapshotSequence"].as_u64())
                .is_some_and(|(hit, now)| hit <= now)
    }

    pub(crate) fn search_key(&mut self, ctx: &Context) -> Option<Key> {
        let (field, pass) = self.inbox.search.field?;
        if pass.checked_add(1) != Some(ctx.cumulative_pass_nr())
            || self.hidden
            || self.archived
            || self.query.trim().is_empty()
            || self.search_covered(ctx)
        {
            return None;
        }
        let k = take_key(ctx, field)?;
        if k == Key::Escape {
            self.query.clear();
            self.results = Value::Null;
            self.inbox.menu.search_changed("");
            self.inbox.search = Search::default();
            return None;
        }
        Some(k)
    }

    // Return true when the live search owns the list, including its
    // loading / empty state. The user's ordinary folder choices stay intact.
    pub(crate) fn search_results(
        &mut self,
        ui: &mut Ui,
        field: &Response,
        query: &str,
        press: Option<Key>,
    ) -> bool {
        if self.archived || self.hidden || query.is_empty() {
            self.inbox.search = Search::default();
            return !self.archived && !query.is_empty();
        }
        let scope = self.search_scope();
        if field.changed() {
            self.inbox.search.checkouts = projects::checkouts(&self.shell);
        }
        let available = self.live_search_reply()
            && !self.pending_sync
            && self.settings.thread_snapshot_ready()
            && self.jobs.provider_catalog_ready(self.jobs.provider_clock());
        let list = if available {
            projects::ranked(
                &self.shell,
                &self.results,
                &self.config,
                query,
                &self.inbox.search.checkouts,
            )
        } else {
            Vec::new()
        };
        let mut choice = self.update_search(field, &list, press, scope);
        if list.is_empty() {
            let env = s(&self.config["environment"], "environmentId");
            // A newer list may keep verified hits, but it cannot prove an older
            // search is still empty. This stricter check never removes a row.
            let complete = available
                && !field.changed()
                && !self.jobs.busy(super::Job::Access)
                && !self.jobs.busy(super::Job::ApplyPermission)
                && !self.permission_pending()
                && self.results["snapshotSequence"] == self.shell["snapshotSequence"]
                && !env.is_empty()
                && env.trim() == env
                && self.shell.get("environmentId").is_none_or(|id| id == env)
                && self.jobs.current_revision() == self.shell["snapshotSequence"].as_u64();
            let owner = self.search_notice_owner(scope);
            let busy = self.jobs.busy(super::Job::Search);
            if let Some(text) = self.inbox.search.empty_caption(owner, busy, complete) {
                crate::theme::caption(ui, text);
            }
            return true;
        }
        let inline = (!self.settings.prefs.compact
            && self.results["snapshotSequence"] == self.shell["snapshotSequence"]
            && self.jobs.current_revision() == self.shell["snapshotSequence"].as_u64()
            && !self.jobs.busy(super::Job::Access)
            && !self.jobs.busy(super::Job::ApplyPermission)
            && !self.permission_pending())
        .then(|| single_titles(&list, query));
        // Use one order for paint and activation. Never open during layout:
        // a focus change or a second response must not cause a second switch.
        for (i, hit) in list.iter().enumerate() {
            if self.search_hit(ui, hit, inline.as_ref().is_some_and(|flags| flags[i])) {
                if choice.is_some() {
                    self.inbox.search.ready = false;
                }
                choice = Some(i);
            }
        }
        // A result click locates a row only in search. Like Enter, leave
        // the ordinary list's one-shot reveal pending until search ends.
        if let Some(i) = choice {
            self.open_search_row(ui.ctx(), &list[i]);
        }
        true
    }

    fn update_search(
        &mut self,
        field: &Response,
        list: &[projects::Hit],
        press: Option<Key>,
        scope: Id,
    ) -> Option<usize> {
        let pass = field.ctx.cumulative_pass_nr();
        let can_open = !list.is_empty()
            && !self.search_covered(&field.ctx)
            && !self.thread_navigation_blocked()
            && self.jobs.current_revision() == self.shell["snapshotSequence"].as_u64()
            // take_key already validated a sole Enter, including Ime::Enabled.
            && (press == Some(Key::Enter) || super::menu::single_input(&field.ctx))
            && field.ctx.input(|i| {
                i.raw.dropped_files.is_empty() && i.raw_scroll_delta == egui::Vec2::ZERO
            });
        let state = &mut self.inbox.search;
        let continuous = state
            .field
            .replace((field.id, pass))
            .is_some_and(|(id, last)| id == field.id && last.checked_add(1) == Some(pass));
        let previous = state.shown.take();
        state.ready = false;
        if state.source.is_some_and(|(owner, _)| owner != scope) {
            state.source = None;
        }
        if list.is_empty() {
            state.press = None;
            state.active = None;
            return None;
        }
        let stamp = Id::new((
            state.source,
            rows(&self.shell, "projects")
                .iter()
                .fold(Id::NULL, |id, p| {
                    id.with((
                        s(p, "id"),
                        s(p, "workspaceRoot"),
                        s(p, "createdAt"),
                        s(p, "title"),
                    ))
                }),
            crate::locale::is_ko(),
            self.generation,
            &self.project,
            &self.thread,
            &self.shell["snapshotSequence"],
            self.settings.prefs.grouped,
            self.settings.prefs.compact,
            list.iter().fold(Id::NULL, |id, hit| {
                let t = &hit.row;
                id.with((
                    key(t),
                    hit.local,
                    hit.receipt_changed,
                    s(t, "title"),
                    s(t, "updatedAt"),
                    s(t, "createdAt"),
                    s(t, "providerInstanceId"),
                    s(&t["modelSelection"], "instanceId"),
                ))
            }),
        ));
        state.shown = Some(stamp);
        state.ready = can_open
            && continuous
            && previous == Some(stamp)
            && field.enabled()
            && !field.changed();
        if !state.ready {
            state.press = None;
        }
        state.painted = false;
        field.ctx.input(|i| {
            let pos = i.pointer.latest_pos();
            state.moved =
                i.focused && !i.pointer.any_down() && state.pointer != pos && pos.is_some();
            state.pointer = pos;
        });
        let stable = continuous
            && previous == Some(stamp)
            && field.has_focus()
            && field.enabled()
            && !field.changed();
        let current = list
            .iter()
            .position(|hit| Some(key(&hit.row)) == state.active);
        let index = current.unwrap_or(0);
        let next = match press.filter(|_| stable) {
            Some(Key::ArrowDown) => (index + 1) % list.len(),
            Some(Key::ArrowUp) => (index + list.len() - 1) % list.len(),
            _ => index,
        };
        state.scroll = current != Some(next) || previous.is_none();
        state.active = Some(key(&list[next].row));
        (stable && current.is_some() && press == Some(Key::Enter)).then_some(next)
    }

    fn search_hit(&mut self, ui: &mut Ui, hit: &projects::Hit, inline: bool) -> bool {
        let row = &hit.row;
        // Scope server rows away from the ordinary list as well: closing a
        // query during a held press must not activate a reused row id.
        let id = (
            if hit.local {
                "sidebar-project-hit"
            } else {
                "sidebar-server-hit"
            },
            self.inbox.search.source,
            self.generation,
            key(row),
        );
        // Only the inter-row gap changes here. Restore the parent's
        // spacing before painting the existing context menu.
        let spacing = ui.spacing().item_spacing.y;
        if inline {
            ui.spacing_mut().item_spacing.y = 1.;
        }
        let r = ui
            .push_id(id, |ui| self.paint_list_row(ui, row, false, inline))
            .inner;
        if inline {
            ui.spacing_mut().item_spacing.y = spacing;
            // If the measured text or a badge required a full card, also
            // restore the parent gap added by push_id after the child.
            if r.rect.height() >= super::card::FULL_HEIGHT {
                ui.add_space((spacing - 1.).max(0.));
            }
        }
        if hit.receipt_changed {
            return false;
        }
        let activate = self.inbox.search.activate_hit(&r);
        if !hit.local && (!r.secondary_clicked() || activate) {
            if r.secondary_clicked() {
                self.open_inbox_menu(ui.ctx(), row);
            }
            r.context_menu(|ui| self.inbox_menu(ui, row, true));
        }
        activate && r.clicked()
    }

    fn open_search_row(&mut self, ctx: &Context, hit: &projects::Hit) {
        let row = &hit.row;
        let thread = s(row, "id");
        let verified = if hit.local {
            !rows(&self.results, "threads")
                .iter()
                .any(|r| r["id"] == thread)
        } else {
            super::menu::unique(&self.results, thread) == Some(row)
        };
        if verified
            && !hit.receipt_changed
            && self.inbox.search.ready
            && self.live_search_reply()
            && self.jobs.current_revision() == self.shell["snapshotSequence"].as_u64()
            && !self.thread_navigation_blocked()
            && self.settings.thread_snapshot_ready()
            && !self.search_covered(ctx)
            && row["id"] != self.thread
            && super::menu::unique(&self.shell, thread) == Some(row)
            && let Some((project, thread)) = self.validated_destination(row)
        {
            self.switch(project, thread);
            self.defer_search_reveal();
        }
    }
}

impl Search {
    fn activate_hit(&mut self, r: &Response) -> bool {
        use egui::PointerButton::{Primary, Secondary};
        if !self.ready || !r.enabled() {
            return false;
        }
        for button in [Primary, Secondary] {
            let token = (r.id, r.interact_rect, button);
            if r.ctx.input(|i| i.pointer.button_pressed(button))
                && (r.clicked_by(button) || r.is_pointer_button_down_on())
            {
                self.press = Some(token);
            }
            if r.clicked_by(button) {
                return self.press.take() == Some(token) && super::row_release_is_valid(r);
            }
        }
        r.clicked() && !r.secondary_clicked() && r.interact_pointer_pos().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{ImeEvent, Modifiers, RawInput};

    #[test]
    fn only_unique_metadata_matches_can_share_a_line() {
        let hit = |title: &str, local, receipt_changed| projects::Hit {
            row: serde_json::json!({"title":title}),
            local,
            receipt_changed,
        };
        let list = [
            hit("Report A", false, false),
            hit("report  a", true, false),
            hit(" REPORT A ", false, true),
            hit("Report B", false, false),
            hit("보고서", true, false),
            hit("본문", false, false),
            hit("", true, false),
            hit("Report C", false, true),
        ];
        assert_eq!(
            single_titles(&list, "report"),
            [false, false, false, true, true, false, false, false]
        );
    }

    #[test]
    fn only_the_issued_visit_and_serial_can_fail_the_current_notice() {
        let (a, b) = (Id::new("a"), Id::new("b"));
        let mut search = Search {
            notice: Some((a, Notice::Pending(3))),
            ..Default::default()
        };
        search.failed(a, 1);
        search.failed(b, 3);
        assert!(search.empty_caption(a, true, false).is_some());
        assert!(search.empty_caption(a, false, false).is_none());
        search.failed(a, 3);
        assert!(search.empty_caption(a, false, false).is_some());
        assert!(search.empty_caption(b, false, false).is_none());
        assert!(search.empty_caption(a, false, false).is_none());
    }

    #[test]
    fn editing_or_changing_visits_does_not_claim_an_empty_result() {
        let owner = Id::new("here");
        let mut search = Search::default();
        assert!(search.empty_caption(owner, false, false).is_none());
        assert!(search.empty_caption(owner, true, false).is_none());
        assert!(search.empty_caption(owner, false, true).is_none());
        search.notice = Some((owner, Notice::Pending(1)));
        assert!(search.confirmed(None).is_none());
        assert!(search.confirmed(Some(2)).is_none());
        search.notice = search.confirmed(Some(1));
        assert!(search.empty_caption(owner, false, false).is_none());
        assert!(search.empty_caption(owner, false, true).is_some());
        search.visit_changed();
        assert!(search.empty_caption(owner, false, true).is_none());
        assert!(search.empty_caption(owner, true, false).is_none());
    }

    #[test]
    fn only_an_independent_key_in_the_previous_search_editor_can_choose_a_result() {
        let ctx = Context::default();
        let field = Id::new("search-test");
        let press = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let frame = |events: Vec<Event>, expected: Option<Key>| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    assert_eq!(take_key(ctx, field), expected);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut query = String::from("item");
                        ui.add(egui::TextEdit::singleline(&mut query).id(field))
                            .request_focus();
                    });
                },
            );
        };
        frame(vec![press(Key::ArrowDown)], None);
        frame(vec![press(Key::ArrowUp)], Some(Key::ArrowUp));
        frame(
            vec![Event::Ime(ImeEvent::Enabled), press(Key::Enter)],
            Some(Key::Enter),
        );
        frame(vec![press(Key::Enter)], None); // held, no intervening release
        let mut release = press(Key::Enter);
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        frame(
            vec![
                release.clone(),
                press(Key::Enter),
                Event::Ime(ImeEvent::Commit("한".into())),
            ],
            None,
        );
        frame(
            vec![release, press(Key::ArrowDown), press(Key::Enter)],
            None,
        );
        frame(vec![press(Key::Escape)], Some(Key::Escape));
        assert!(ctx.memory(|m| m.has_focus(field)));
    }
}
