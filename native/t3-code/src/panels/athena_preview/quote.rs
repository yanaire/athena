//! A quote is an edit request, never a send request. The right panel renders
//! before the composer. Only apply after the composer has handled that frame.
use super::{App, Visit};
use crate::{
    app::{Draft, rows, s},
    commands::composer_id,
    jobs::Job,
    panels::Panel,
};
use egui::{Context, Event, Id};

pub(super) struct Edit {
    visit: Visit,
    before: Draft,
    text: String,
    frame: u64,
}

impl Edit {
    pub(super) fn new(visit: Visit, draft: &Draft, text: String, ctx: &Context) -> Self {
        Self {
            visit,
            before: draft.clone(),
            text,
            frame: ctx.cumulative_frame_nr(),
        }
    }
    pub(super) fn append(self, current: Option<Visit>, draft: &mut Draft, frame: u64) -> bool {
        if current != Some(self.visit)
            || *draft != self.before
            || frame != self.frame
            || self.text.is_empty()
        {
            return false;
        }
        if !draft.text.is_empty() {
            draft.text.push_str("\n\n");
        }
        draft.text.push_str(&self.text);
        true
    }
}

impl App {
    pub(super) fn sample_anchor(&self, visit: Visit) -> Id {
        // A pointer press on the old text or the old language must not activate
        // an identically positioned control on a different draft.
        visit.id().with((
            &self.draft.text,
            &self.draft.attachments,
            crate::locale::is_ko(),
        ))
    }

    pub(super) fn quote_ready(&self, ctx: &Context) -> bool {
        self.tools.panel == Panel::AthenaPreview
            && !self.archived
            && !self.settings.visible
            && !self.commands.palette
            && !self.commands.picker.open()
            && self.moving.is_none()
            && self.rewind.is_none()
            && self.rename.is_none()
            && !self.stash_open
            && self.sending.is_none()
            && !self.voice.busy()
            && !self.pending_sync
            && !self.tools.dirty()
            && self.queue.can_append_example()
            && !self.commands.ime_active()
            && ![
                Job::Send,
                Job::Mutate,
                Job::Attachment,
                Job::Rewind,
                Job::Fork,
                Job::Create,
                Job::Side,
            ]
            .into_iter()
            .any(|j| self.jobs.busy(j))
            && !matches!(
                s(&self.detail["thread"]["handoff"], "state"),
                "departed" | "moving" | "pending"
            )
            && !rows(&self.detail, "runtimeRequests")
                .iter()
                .any(|r| r["status"] == "pending")
            && !rows(&self.detail, "turnItems")
                .iter()
                .any(|r| r["secretStatus"] == "pending" && r["completedAt"].is_null())
            && ctx.input(|i| {
                i.focused
                    && !i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Ime(_)
                                | Event::Paste(_)
                                | Event::Cut
                                | Event::Text(_)
                                | Event::Key { pressed: true, .. }
                        )
                    })
            })
    }

    pub(crate) fn apply_sample_quote(&mut self, ctx: &Context) {
        let Some(edit) = self.tools.athena_preview.pending.take() else {
            return;
        };
        if !self.quote_ready(ctx)
            || !edit.append(
                self.sample_visit(),
                &mut self.draft,
                ctx.cumulative_frame_nr(),
            )
        {
            return;
        }
        let id = composer_id(&self.thread);
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let end = egui::text::CCursor::new(self.draft.text.chars().count());
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        egui::TextEdit::store_state(ctx, id, state);
        self.commands.recall = Default::default();
        self.commands.maximized = false;
        self.focus = true;
        ctx.request_repaint();
    }
}
