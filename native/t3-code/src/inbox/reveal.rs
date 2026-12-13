//! Reveal a selected row once, never drive the selection from scrolling.
use super::{App, Job, rows, s};
use egui::{Context, Id, Key, Response, Ui};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Reveal {
    pass: Option<u64>,
    visit: Option<Id>,
    profile: Option<Id>,
    owner: Option<Id>,
    pending: bool,
    ready: bool,
}

impl Reveal {
    fn observe(&mut self, pass: u64, visit: Id) -> bool {
        self.ready = false;
        let remounted = self.pass.replace(pass).and_then(|p| p.checked_add(1)) != Some(pass);
        if self.visit.replace(visit) != Some(visit) {
            self.pending = true;
            self.owner = None;
            self.profile = None;
        }
        self.pending |= remounted;
        self.pending
    }
}

impl App {
    fn reveal_visit(&self) -> Id {
        Id::new((self.generation, &self.project, &self.thread))
    }

    // A pointer activation already located its row. It need not wait for
    // the detail request, even if the pointer leaves before the next frame.
    pub(super) fn skip_clicked_reveal(&mut self) {
        self.inbox.reveal = Reveal {
            pass: self.inbox.reveal.pass,
            visit: Some(self.reveal_visit()),
            ..Reveal::default()
        };
    }

    pub(crate) fn prepare_sidebar_reveal(&mut self, ctx: &Context) {
        let pass = ctx.cumulative_pass_nr();
        let visit = self.reveal_visit();
        let state = &mut self.inbox.reveal;
        if !state.observe(pass, visit) {
            return;
        }

        // Keep an opaque checkout key while awaiting a delayed detail.
        // A root or profile replacement is not a new navigation intent.
        let env = s(&self.config["environment"], "environmentId");
        if !env.is_empty() {
            let profile = Id::new((env, self.jobs.provider_clock()));
            if *state.profile.get_or_insert(profile) != profile {
                state.pending = false;
                return;
            }
        }
        let project = rows(&self.shell, "projects")
            .iter()
            .find(|p| p["id"] == self.project);
        if let Some(p) = project {
            let owner = Id::new((s(p, "workspaceRoot"), s(p, "createdAt")));
            if *state.owner.get_or_insert(owner) != owner {
                state.pending = false;
                return;
            }
        }
        // The user's scroll, pointer gesture or explicit disclosure wins
        // even if the selected row is still waiting for its shell.
        if self.archived
            || self.thread.trim().is_empty()
            || self.inbox.filtered()
            || ctx.input(|i| {
                i.pointer.any_down()
                    || i.pointer.any_released()
                    || i.raw_scroll_delta != egui::Vec2::ZERO
                    || i.smooth_scroll_delta != egui::Vec2::ZERO
                    || i.key_pressed(Key::Enter)
                    || i.key_pressed(Key::Space)
            })
        {
            self.inbox.reveal.pending = false;
            return;
        }
        // A search result is not an active list row. Don't compete with
        // its own keyboard highlight, a modal or a user's current edit.
        self.inbox.reveal.ready = !self.hidden
            && !env.trim().is_empty()
            && self.query.trim().is_empty()
            && !self.pending_sync
            && !self.jobs.busy(Job::Shell)
            && !self.jobs.busy(Job::Thread)
            && self.settings.thread_snapshot_ready()
            && !self.composer_covered()
            && !self.commands.ime_active()
            && !self.commands.palette
            && !self.commands.picker.open()
            && !self.commands.find
            && self.rename.is_none()
            && !self.guest.dialog_open()
            && !self.inbox.tag_dialog_open()
            && !self.tools.review.dialog_open()
            && !self.stash_open
            && !self.forge.open()
            && !self.outputs_sheet_layout(ctx)
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && ctx.input(|i| i.focused);
    }

    pub(super) fn reveal_sidebar_row(&mut self, ui: &Ui, r: &Response, row: &Value) {
        if !self.inbox.reveal.ready || self.detail["thread"]["id"] != self.thread {
            return;
        }
        // Reached only from list_row for the selected id. No expansion,
        // navigation, focus changes, or retries after a completed visit.
        self.inbox.reveal.ready = false;
        self.inbox.reveal.pending = false;
        // egui's hovered bit may still describe the old, pre-reflow rect.
        let under_pointer = r.hovered()
            && ui.input(|i| {
                i.pointer
                    .hover_pos()
                    .is_some_and(|p| r.interact_rect.contains(p))
            });
        if under_pointer
            || self.inbox.reveal.visit != Some(self.reveal_visit())
            || row["projectId"] != self.project
            || self.validated_destination(row).is_none()
        {
            return;
        }
        // egui expands a scroll area's clip by its visual margin. Check
        // the actual viewport and ask for only the missing edge.
        let clip = ui.clip_rect().shrink(ui.visuals().clip_rect_margin);
        if r.rect.top() < clip.top() || r.rect.bottom() > clip.bottom() {
            ui.scroll_to_rect_animation(
                r.rect.expand(ui.visuals().clip_rect_margin),
                None,
                egui::style::ScrollAnimation::none(),
            );
        }
    }
}

#[test]
fn revealing_once_does_not_follow_subsequent_reordering() {
    let a = Id::new(("a", 1));
    let b = Id::new(("b", 2));
    let mut state = Reveal::default();
    assert!(state.observe(10, a));
    assert!(state.observe(11, a)); // awaiting detail
    state.pending = false;
    assert!(!state.observe(12, a));
    assert!(state.observe(14, a)); // no sidebar in pass 13
    state.pending = false;
    assert!(state.observe(15, b));
    state.pending = false;
    assert!(state.observe(16, a.with(3)));
}
