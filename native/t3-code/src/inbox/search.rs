//! The focused live-search editor owns these keys, never global navigation.
//! Keep its highlight separate from the open conversation and menu authority.
use super::{App, Value, rows, s};
use egui::{Context, Event, Id, Key, Response, Ui};

mod projects;

#[derive(Default)]
pub(super) struct Search {
    // Read-only provenance can survive opening a hit. A menu mutation cannot.
    source: Option<(Id, u64)>,
    field: Option<(Id, u64)>,
    shown: Option<Id>,
    active: Option<Id>,
    scroll: bool,
    painted: bool,
    pointer: Option<egui::Pos2>,
    moved: bool,
    project_ready: bool,
    press: Option<(Id, egui::Rect)>,
}

fn key(row: &Value) -> Id {
    Id::new((s(row, "environmentId"), s(row, "projectId"), s(row, "id")))
}

impl Search {
    pub(super) fn visit_changed(&mut self) {
        self.field = None;
        self.shown = None;
        self.project_ready = false;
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

    pub(super) fn remember_search_reply(&mut self, serial: Option<u64>) {
        self.inbox.search = Search {
            source: serial.map(|n| (self.search_scope(), n)),
            field: self.inbox.search.field,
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

    pub(crate) fn search_results(
        &mut self,
        field: &Response,
        leading: &[Value],
        visible: &[&Value],
        trailing: &[Value],
        press: Option<Key>,
    ) {
        if self.archived || self.hidden || self.query.trim().is_empty() {
            self.inbox.search = Search::default();
            return;
        }
        let pass = field.ctx.cumulative_pass_nr();
        let current = self.live_search_reply();
        let can_open = !(leading.is_empty() && trailing.is_empty())
            && !self.search_covered(&field.ctx)
            && !self.thread_navigation_blocked()
            && self.jobs.current_revision() == self.shell["snapshotSequence"].as_u64()
            // take_key already validated a sole Enter, including Ime::Enabled.
            && (press == Some(Key::Enter) || super::menu::single_input(&field.ctx))
            && field.ctx.input(|i| {
                i.raw.dropped_files.is_empty() && i.raw_scroll_delta == egui::Vec2::ZERO
            });
        let scope = self.search_scope();
        let state = &mut self.inbox.search;
        let continuous = state
            .field
            .replace((field.id, pass))
            .is_some_and(|(id, last)| id == field.id && last.checked_add(1) == Some(pass));
        let previous = state.shown.take();
        state.project_ready = false;
        if state.source.is_none_or(|(owner, _)| owner != scope) {
            state.source = None;
            return;
        }
        if !current {
            return;
        }
        // Search expands every group, but project order can differ from hit order.
        let projects = rows(&self.shell, "projects");
        let grouped: Vec<_>;
        let server = if self.settings.prefs.grouped {
            grouped = projects
                .iter()
                .flat_map(|p| {
                    visible
                        .iter()
                        .copied()
                        .filter(move |t| t["projectId"] == p["id"])
                })
                .collect();
            &grouped[..]
        } else {
            visible
        };
        let list = leading
            .iter()
            .chain(server.iter().copied())
            .chain(trailing)
            .collect::<Vec<_>>();
        if list.is_empty() {
            state.active = None;
            return;
        }
        let roots = projects.iter().fold(Id::NULL, |id, p| {
            id.with((
                s(p, "id"),
                s(p, "workspaceRoot"),
                s(p, "title"),
                s(p, "createdAt"),
            ))
        });
        let stamp = Id::new((
            state.source,
            (roots, leading.len(), trailing.len(), crate::locale::is_ko()),
            self.generation,
            &self.project,
            &self.thread,
            &self.shell["snapshotSequence"],
            self.settings.prefs.grouped,
            self.settings.prefs.compact,
            list.iter().fold(Id::NULL, |id, t| {
                id.with((
                    key(t),
                    s(t, "title"),
                    s(t, "updatedAt"),
                    s(t, "createdAt"),
                    s(t, "providerInstanceId"),
                    s(&t["modelSelection"], "instanceId"),
                ))
            }),
        ));
        state.shown = Some(stamp);
        state.project_ready = can_open
            && continuous
            && previous == Some(stamp)
            && field.enabled()
            && !field.changed();
        if !state.project_ready {
            state.press = None;
        }
        state.painted = false;
        field.ctx.input(|i| {
            let pos = i.pointer.latest_pos();
            state.moved =
                i.focused && !i.pointer.any_down() && state.pointer != pos && pos.is_some();
            state.pointer = pos;
        });
        let stable =
            previous == Some(stamp) && field.has_focus() && field.enabled() && !field.changed();
        let current = list.iter().position(|t| Some(key(t)) == state.active);
        let index = current.unwrap_or(0);
        let next = match press.filter(|_| stable) {
            Some(Key::ArrowDown) => (index + 1) % list.len(),
            Some(Key::ArrowUp) => (index + list.len() - 1) % list.len(),
            _ => index,
        };
        state.scroll = current != Some(next) || previous.is_none();
        let row = list[next];
        state.active = Some(key(row));
        if stable && current.is_some() && press == Some(Key::Enter) {
            self.open_search_row(
                &field.ctx,
                row,
                next < leading.len() || next >= leading.len() + server.len(),
            );
        }
    }

    fn open_search_row(&mut self, ctx: &Context, row: &Value, local: bool) -> bool {
        let thread = s(row, "id");
        let verified = if local {
            self.inbox.search.project_ready
                && self.live_search_reply()
                && self.jobs.current_revision() == self.shell["snapshotSequence"].as_u64()
                && !rows(&self.results, "threads")
                    .iter()
                    .any(|r| r["id"] == thread)
        } else {
            super::menu::unique(&self.results, thread) == Some(row)
        };
        if verified
            && !self.thread_navigation_blocked()
            && !self.settings.visible
            && self.settings.thread_snapshot_ready()
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && row["id"] != self.thread
            && super::menu::unique(&self.shell, thread) == Some(row)
            && let Some((project, thread)) = self.validated_destination(row)
        {
            self.switch(project, thread);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{ImeEvent, Modifiers, RawInput};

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
