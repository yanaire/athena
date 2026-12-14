//! A one-shot correction for returning to a thread after earlier rows
//! moved. Normal scrolling (including end-follow) still belongs to egui.
use super::{App, rows, s, timeline_end, user_message};
use egui::{Align, Event, Id, Rect, Ui, scroll_area::ScrollAreaOutput, vec2};
use serde_json::Value;

#[derive(Clone, Copy)]
struct Place {
    row: Id,
    within: f32,
}

// One bounded, temporary table per chat viewport. No message data, file
// locations, absolute scroll coordinates or settings are recorded here.
#[derive(Default, Clone)]
struct Book {
    visit: Option<Id>,
    places: Vec<(Id, Place)>,
}

impl Book {
    fn enter(&mut self, lane: Id, visit: Id) -> Option<Place> {
        if self.visit.replace(visit) == Some(visit) {
            return None;
        }
        self.places
            .iter()
            .rev()
            .find(|(id, _)| *id == lane)
            .map(|(_, p)| *p)
    }

    fn remember(&mut self, lane: Id, place: Option<Place>) {
        if let Some(i) = self.places.iter().rposition(|(id, _)| *id == lane) {
            self.places.remove(i);
        }
        if let Some(place) = place {
            if self.places.len() == 100 {
                self.places.remove(0);
            }
            self.places.push((lane, place));
        }
    }
}

#[derive(Clone, Copy, Hash)]
struct Lane<'a> {
    environment: &'a str,
    project: &'a str,
    thread: &'a str,
    archived: bool,
}

fn identity(item: &Value) -> Id {
    Id::new((
        s(item, "type"),
        s(item, "id"),
        s(item, "messageId"),
        s(item, "runId"),
    ))
}

impl<'a> Lane<'a> {
    fn current(app: &'a App) -> Self {
        Self {
            environment: s(&app.config["environment"], "environmentId"),
            project: &app.project,
            thread: &app.thread,
            archived: app.archived,
        }
    }

    fn key(self, ui: &Ui) -> Id {
        Id::new(("chat-reading", ui.ctx().viewport_id(), self))
    }

    // Check only the candidate, against *all* items including skipped ones.
    fn row(self, items: &[Value], index: usize) -> Option<Id> {
        let item = items.get(index)?;
        let id = s(item, "id");
        if self.archived
            || id.trim().is_empty()
            || item["threadId"] != self.thread
            || item.get("sourceThreadId").is_some_and(|v| v != self.thread)
            || item
                .get("environmentId")
                .is_some_and(|v| v != self.environment)
            || item.get("projectId").is_some_and(|v| v != self.project)
            || !item["context"]["guest"].is_null()
            || item["streaming"] == true
            || !match s(item, "type") {
                "user_message" => user_message::plain(item),
                "assistant_message" => {
                    item["streaming"] == false
                        && item["delivery"] != "async"
                        && !s(item, "text").trim().is_empty()
                }
                _ => false,
            }
            || items
                .iter()
                .enumerate()
                .any(|(n, r)| n != index && s(r, "id") == id)
        {
            return None;
        }
        Some(identity(item))
    }
}

fn quiet(ui: &Ui) -> bool {
    ui.is_enabled()
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.top_modal_layer().is_none())
        && ui.ctx().dragged_id().is_none()
        && ui.input(|i| {
            i.focused
                && !i.pointer.any_down()
                && i.smooth_scroll_delta.y == 0.
                && i.raw.events.iter().all(|e| {
                    matches!(
                        e,
                        Event::PointerMoved(_)
                            | Event::MouseMoved(_)
                            | Event::Key { pressed: false, .. }
                    )
                })
        })
}

pub(super) struct Reading {
    book: Id,
    lane: Id,
    seek: Option<(usize, f32)>,
    first: Option<(usize, f32, f32)>,
    track: bool,
}

impl Reading {
    pub(super) fn begin(app: &App, ui: &Ui, blocked: bool) -> Self {
        let track = !blocked
            && app.command_target().is_some_and(|target| {
                app.settings.ready_checkout(&target).is_some()
                    && [target.row, &target.detail["thread"]]
                        .iter()
                        .all(|t| t["guestShare"].is_null() && t["handoff"].is_null())
            });
        Self::open(
            ui,
            Lane::current(app),
            app.generation,
            rows(&app.detail, "turnItems"),
            track,
        )
    }

    fn open(ui: &Ui, scope: Lane<'_>, generation: u64, items: &[Value], track: bool) -> Self {
        let lane = scope.key(ui);
        let book = ui.id().with(("reading-positions", ui.ctx().viewport_id()));
        // Consume even if blocked, contested or missing. A later response,
        // dismissing a menu or finishing a drag must never pull the view back.
        let previous = ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Book>(book)
                .enter(lane, lane.with(generation))
        });
        let seek = previous.filter(|_| track && quiet(ui)).and_then(|p| {
            let index = items.iter().position(|item| identity(item) == p.row)?;
            scope.row(items, index).map(|_| (index, p.within))
        });
        Self {
            book,
            lane,
            seek,
            first: None,
            track,
        }
    }

    pub(super) fn messages(&self, thread: &str, reveal: bool) -> egui::ScrollArea {
        // Isolate the old pixel fallback too: different projects/environments
        // may use exactly the same thread ID.
        timeline_end::messages(thread, reveal || self.seek.is_some()).id_salt(self.lane)
    }

    pub(super) fn row(&mut self, ui: &Ui, slot: usize, rect: Rect) {
        if !self.track || !rect.is_positive() || !rect.is_finite() {
            return;
        }
        if let Some((wanted, within)) = self.seek {
            if wanted == slot {
                // Align::Min subtracts item spacing. Keep part of a row
                // visible even if it became substantially shorter.
                let shift = within.min((rect.height() - 1.).max(0.)) + ui.spacing().item_spacing.y;
                ui.scroll_to_rect(rect.translate(vec2(0., shift)), Some(Align::Min));
            }
        } else if self.first.is_none()
            && ui.clip_rect().intersects(rect)
            && rect.bottom() > ui.clip_rect().top()
            && rect.top() < ui.clip_rect().bottom()
        {
            let top = ui.clip_rect().top();
            self.first = Some((slot, top - rect.top(), top - ui.max_rect().top()));
        }
    }

    pub(super) fn finish(self, ui: &Ui, app: &App, scroll: &ScrollAreaOutput<()>) {
        self.save(
            ui,
            Lane::current(app),
            rows(&app.detail, "turnItems"),
            scroll,
        );
    }

    fn save(self, ui: &Ui, scope: Lane<'_>, items: &[Value], scroll: &ScrollAreaOutput<()>) {
        if self.seek.is_some() || self.lane != scope.key(ui) {
            return;
        }
        let place = self.first.and_then(|(index, within, painted)| {
            // The end button can re-arm follow after the ScrollArea closed.
            // Observe its final offset even if the user leaves immediately.
            let offset = egui::scroll_area::State::load(ui.ctx(), scroll.id)?
                .offset
                .y;
            // The wheel, scrollbar and explicit jumps can take effect after
            // layout. Never record the previous geometry as the new position.
            if (painted - offset).abs() > 1.
                || scroll.state.velocity().y != 0.
                || scroll.content_size.y - scroll.inner_rect.height() - offset <= 1.
            {
                return None;
            }
            Some(Place {
                row: scope.row(items, index)?,
                within,
            })
        });
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Book>(self.book)
                .remember(self.lane, place)
        });
    }
}

#[cfg(test)]
mod tests;
