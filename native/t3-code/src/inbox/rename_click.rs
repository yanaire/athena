//! A mouse gesture on the already-open conversation, never a deferred
//! rename request. No pointer state is persisted or sent to the server.
use super::{App, Job, Value, awareness, draft_mark, s};
use egui::{Event, Id, PointerButton::Primary, Pos2, Rect, Response};

pub(super) struct Gesture {
    owner: Option<Id>,
    rect: Rect,
    pass: u64,
    down: bool,
    first: Option<(Pos2, f64)>,
}

impl App {
    pub(crate) fn row_rename_session(&self) -> Option<Id> {
        let current = self.command_target()?;
        self.settings.ready_checkout(&current)?;
        let row = current.row;
        let detail = &current.detail["thread"];
        if row["createdBy"] != "user"
            || row["creationSource"] != "web"
            || !draft_mark::local(detail)
            || row["modelSelection"]["instanceId"] != self.provider
            || ["createdAt", "creationSource", "createdBy"]
                .iter()
                .any(|key| detail[*key] != row[*key])
        {
            return None;
        }
        // mark_scope covers the project root, account, observed access epoch,
        // creation identity and local ownership. Title changes alone are not a switch.
        self.mark_scope(row)
    }

    fn rename_owner(&self, r: &Response, row: &Value) -> Option<Id> {
        let current = self.command_target()?;
        let detail = &current.detail["thread"];
        let (visited, run) = self.inbox.visit.as_ref()?;
        if visited != &self.thread
            || run != s(row, "latestRunCompletedAt")
            || self.inbox.suppressed.is_some()
            || self.jobs.busy(Job::Visit)
            || self.jobs.busy(Job::Config)
            || self.fresh_composer
            || self.inbox.filtered()
            || !self.query.trim().is_empty()
            || self.thread_navigation_blocked()
            || egui::Popup::is_any_open(&r.ctx)
            || self.jobs.current_revision()? != self.shell["snapshotSequence"].as_u64()?
            || awareness::unread(row)
            || awareness::settled(row)
            || !row["snoozedUntil"].is_null()
            || !row["activeRunId"].is_null()
            || !matches!(s(row, "status"), "completed" | "idle")
            || !detail["activeRunId"].is_null()
            || !detail["pendingRuntimeRequest"].is_null()
            || !row["titleRegeneration"].is_null()
            || !detail["titleRegeneration"].is_null()
            || s(row, "title").trim().is_empty()
            || detail["title"] != row["title"]
        {
            return None;
        }
        let (menu, _) = self.inbox_choices(&r.ctx, row)?;
        Some(menu.with((
            self.row_rename_session()?,
            r.id,
            r.layer_id,
            r.ctx.viewport_id(),
        )))
    }

    pub(super) fn active_row_gesture(&mut self, r: &Response, row: &Value, slim: bool) -> bool {
        let release = r.clicked_by(Primary);
        let active = !slim && row["id"] == self.thread && row["projectId"] == self.project;
        if !active && !release {
            return false;
        }
        let press = active
            && (r.is_pointer_button_down_on() || release)
            && r.ctx.input(|i| i.pointer.button_pressed(Primary));
        if !press && self.inbox.rename_click.is_none() {
            return false;
        }
        let mut old = self.inbox.rename_click.take();
        let pass = r.ctx.cumulative_pass_nr();
        let (pos, now, clean) = r.ctx.input(|i| {
            let clean = i.focused
                && i.modifiers.is_none()
                && i.raw.dropped_files.is_empty()
                && i.raw.events.iter().all(|event| match event {
                    Event::PointerMoved(_) | Event::MouseMoved(_) => true,
                    Event::PointerButton {
                        button: Primary,
                        modifiers,
                        pos,
                        ..
                    } => modifiers.is_none() && r.interact_rect.contains(*pos),
                    _ => false,
                });
            (i.pointer.interact_pos(), i.time, clean)
        });
        let options = r.ctx.options(|o| o.input_options);
        let first = old.as_ref().and_then(|g| g.first);
        let owned_press = old.as_ref().is_some_and(|g| {
            g.down && g.rect == r.interact_rect && g.pass.checked_add(1) == Some(pass)
        });
        let close = first.is_some_and(|(origin, at)| {
            (0.0..options.max_double_click_delay).contains(&(now - at))
                && pos.is_some_and(|p| origin.distance(p) <= options.max_click_dist)
                && r.interact_rect.contains(origin)
        });
        let owner = (active && clean && r.enabled())
            .then(|| self.rename_owner(r, row))
            .flatten();
        if let Some(g) = &mut old {
            if g.pass.checked_add(1) != Some(pass) || g.rect != r.interact_rect || g.owner != owner
            {
                g.owner = None;
            }
            g.pass = pass;
        }
        if press && !close {
            old = owner.map(|id| Gesture {
                owner: Some(id),
                rect: r.interact_rect,
                pass,
                down: true,
                first: None,
            });
        } else if press && let Some(g) = &mut old {
            g.down = true;
        }
        let Some(mut g) = old else { return false };
        if !release {
            if g.first
                .is_some_and(|(_, t)| now - t < options.max_double_click_delay)
                || g.down && r.is_pointer_button_down_on()
            {
                self.inbox.rename_click = Some(g);
            }
            return false;
        }
        let valid = g.down && g.owner.is_some();
        g.down = false;
        if close && (r.double_clicked() || r.triple_clicked()) {
            // A stale second click must not reopen, switch to a replacement
            // row, or be replayed once the detail or permissions catch up.
            if valid && r.double_clicked() {
                self.open_row_rename();
            }
            g.owner = None;
        } else if valid && !close {
            // Re-running switch here would discard the loaded detail and
            // create a new visit before the second half of this gesture.
            self.focus = true;
            self.skip_clicked_reveal();
        } else {
            // Do not convert a valid press invalidated before release
            // into an ordinary switch across visits.
            return first.is_none() && owned_press;
        }
        g.first = pos.map(|point| (point, now));
        self.inbox.rename_click = Some(g);
        true
    }
}
