//! Navigation belongs to the focused find field, never to a global Enter.
mod bar;
mod marks;
use super::{Commands, Context, Key, Modifiers, Ui, Value, s};
use egui::{Event, Id};
pub(crate) use marks::Mark;

// A find request lasts for one timeline pass. Keep it separate from
// explicitly assigned scroll_to destinations, which may wait for a row.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Visit {
    environment: String,
    project: String,
    thread: String,
    generation: u64,
    clock: (i64, u64),
    archived: bool,
}

pub(super) struct Jump {
    visit: Visit,
    row: String,
    occurrence: usize,
    pass: u64,
}

impl super::App {
    pub(super) fn find_visit(&self) -> Visit {
        Visit {
            environment: s(&self.config["environment"], "environmentId").to_owned(),
            project: self.project.clone(),
            thread: self.thread.clone(),
            generation: self.generation,
            clock: self.jobs.provider_clock(),
            archived: self.archived,
        }
    }

    pub(crate) fn timeline_matches<'a>(&self, detail: &'a Value) -> marks::Results<'a> {
        if self.commands.find
            && let Some(session) = &self.commands.find_session
        {
            let visit = self.find_visit();
            if session.owns(&visit) {
                return visit.results(detail, &self.commands.find_query);
            }
        }
        marks::Results::default()
    }

    pub(crate) fn prepare_find_jump(&mut self, ctx: &Context) -> bool {
        if self.commands.find_jump.is_none() {
            return false;
        }
        let direct = self.commands.scroll_to.is_some();
        let visit = self.find_visit();
        self.commands
            .claim_find_jump(ctx.cumulative_pass_nr(), &self.detail, visit);
        !direct && self.commands.scroll_to.is_some()
    }
}

// Match the fork's spelling rules without changing the displayed source.
// Keep folds one scalar to one scalar; e.g. İ must not add a combining dot.
fn folded(value: &str) -> String {
    if value.is_ascii() {
        return value.to_ascii_lowercase();
    }
    value
        .chars()
        .map(|ch| match ch {
            '“' | '”' => '"',
            '‘' | '’' => '\'',
            'İ' => 'i',
            'ς' | 'Σ' => 'σ',
            _ => {
                let mut lower = ch.to_lowercase();
                let c = lower.next().unwrap_or(ch);
                if lower.next().is_none() && c.len_utf16() == ch.len_utf16() {
                    c
                } else {
                    ch
                }
            }
        })
        .collect()
}

// ECMAScript trim includes the byte order mark but not the NEXT LINE control.
fn term(query: &str) -> &str {
    query.trim_matches(|ch: char| ch == '\u{feff}' || (ch != '\u{85}' && ch.is_whitespace()))
}

impl Visit {
    fn owns(&self, row: &Value) -> bool {
        row.get("threadId").is_none_or(|v| v == &self.thread)
            && row.get("projectId").is_none_or(|v| v == &self.project)
            && row
                .get("environmentId")
                .is_none_or(|v| v == &self.environment)
    }
}

impl Commands {
    fn claim_find_jump(&mut self, pass: u64, detail: &Value, visit: Visit) {
        if let Some(jump) = self.find_jump.take()
            && self.find
            && self.scroll_to.is_none()
            && jump.pass.checked_add(1) == Some(pass)
            && jump.visit == visit
            && visit
                .results(detail, &self.find_query)
                .target(self.find_index)
                == Some((jump.row.as_str(), jump.occurrence))
        {
            self.scroll_to = Some(jump.row);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Previous,
    Next,
}

// Singleline TextEdit surrenders focus on Enter. Test the actual field ID
// before drawing it and take only the unambiguous key owned by this editor.
fn step(ui: &Ui, editor: Id) -> Option<Step> {
    if !ui.is_enabled() || !ui.memory(|m| m.has_focus(editor) && m.had_focus_last_frame(editor)) {
        return None;
    }
    ui.input_mut(|i| {
        if !i.focused {
            return None;
        }
        let mut intent = None;
        let mut mixed = false;
        i.events.retain(|event| match event {
            Event::Key {
                key: Key::Enter,
                pressed: true,
                modifiers,
                repeat,
                ..
            } if *modifiers == Modifiers::NONE || *modifiers == Modifiers::SHIFT => {
                mixed |= *repeat || intent.is_some();
                intent = Some(if modifiers.shift {
                    Step::Previous
                } else {
                    Step::Next
                });
                false
            }
            Event::Key { pressed: true, .. }
            | Event::PointerButton { .. }
            | Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::WindowFocused(_)
            | Event::Ime(egui::ImeEvent::Preedit(_) | egui::ImeEvent::Commit(_)) => {
                mixed = true;
                true
            }
            _ => true,
        });
        if mixed { None } else { intent }
    })
}

// The query and its TextEdit history outlive focus changes, not a thread
// visit. Provider refreshes and switching sidebar lists are not navigation.
pub(super) struct Session {
    visit: Visit,
    editor: Id,
    refocus: bool,
    lane: Option<egui::Rect>,
}

impl Session {
    fn owns(&self, visit: &Visit) -> bool {
        self.visit.environment == visit.environment
            && self.visit.project == visit.project
            && self.visit.thread == visit.thread
            && self.visit.generation == visit.generation
    }
}

impl Commands {
    pub(super) fn open_find(&mut self, ctx: &Context, visit: Visit) {
        if let Some(session) = self.find_session.as_mut()
            && session.owns(&visit)
        {
            session.refocus = true;
            return;
        }
        self.close_find(ctx);
        self.find = true;
        self.find_session = Some(Session {
            visit,
            editor: Id::new(("thread-find-input", ctx.cumulative_pass_nr())),
            refocus: true,
            lane: None,
        });
    }

    fn close_find(&mut self, ctx: &Context) {
        self.find = false;
        self.find_query.clear();
        self.find_index = 0;
        self.find_jump = None;
        if let Some(session) = self.find_session.take() {
            let field = session.editor;
            if self.ime_owner == Some(field) {
                self.ime_owner = None;
            }
            ctx.memory_mut(|m| m.surrender_focus(field));
            ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field));
        }
    }

    pub(crate) fn place_find(&mut self, ui: &Ui, lane: egui::Rect) {
        if let Some(session) = &mut self.find_session {
            session.lane = Some(lane.intersect(ui.clip_rect()));
        }
    }

    pub(super) fn find_window(
        &mut self,
        ctx: &Context,
        detail: &Value,
        covered: bool,
        visit: Visit,
    ) {
        let Some(session) = self.find_session.as_mut().filter(|s| s.owns(&visit)) else {
            self.close_find(ctx);
            return;
        };
        let editor = session.editor;
        let refocus = std::mem::take(&mut session.refocus);
        // The timeline paints first. A jump it did not consume has expired.
        self.find_jump = None;
        let keys = !covered
            && !refocus
            && self.ime_owner.is_none()
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && ctx.input(|i| i.focused);
        let mut owns_escape = false;
        let mut visible = true;
        let lane = session.lane.take().unwrap_or_else(|| {
            let mut area = ctx.content_rect();
            area.min.y += 52.;
            area
        });
        let size = egui::vec2((lane.width() - 24.).clamp(176., 280.), 36.);
        let anchor = lane.right_top() + egui::vec2(-12. - size.x, 12.);
        egui::Area::new(editor.with("find-bar"))
            .fixed_pos(anchor)
            .default_size(size)
            .order(egui::Order::Middle)
            .movable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                let frame = egui::Rect::from_min_size(ui.min_rect().min, size);
                let rounding = egui::CornerRadius::same(12);
                let shadow = egui::epaint::Shadow {
                    offset: [0, 3],
                    blur: 12,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(if ui.visuals().dark_mode {
                        70
                    } else {
                        30
                    }),
                };
                ui.painter().add(shadow.as_shape(frame, rounding));
                ui.painter().rect(
                    frame,
                    rounding,
                    crate::theme::surface(),
                    egui::Stroke::new(1.0_f32, crate::theme::border()),
                    egui::StrokeKind::Inside,
                );
                let intent = if keys { step(ui, editor) } else { None };
                let (field, bar) = bar::field(ui, editor, &mut self.find_query);
                debug_assert_eq!(editor, field.id);
                owns_escape = ui.memory(|m| m.had_focus_last_frame(field.id));
                if refocus {
                    field.request_focus();
                }
                if field.changed() {
                    self.find_index = 0;
                }
                let items = visit.results(detail, &self.find_query);
                let buttons = bar.controls(ui, items.len());
                owns_escape |= ui.memory(|m| {
                    m.had_focus_last_frame(buttons.previous.id)
                        || m.had_focus_last_frame(buttons.next.id)
                        || m.had_focus_last_frame(buttons.close.id)
                });
                let clicked = |button: &egui::Response| {
                    if keys {
                        button.clicked()
                    } else {
                        button.clicked_by(egui::PointerButton::Primary)
                    }
                };
                if clicked(&buttons.close) {
                    visible = false;
                }
                if visible && !items.is_empty() {
                    let mut navigate = field.changed();
                    if clicked(&buttons.previous) || intent == Some(Step::Previous) {
                        self.find_index = (self.find_index + items.len() - 1) % items.len();
                        navigate = true;
                    } else if clicked(&buttons.next) || intent == Some(Step::Next) {
                        self.find_index = (self.find_index + 1) % items.len();
                        navigate = true;
                        field.request_focus();
                    }
                    self.find_index = self.find_index.min(items.len() - 1);
                    if navigate && let Some((row, occurrence)) = items.target(self.find_index) {
                        self.find_jump = Some(Jump {
                            visit: visit.clone(),
                            row: row.to_owned(),
                            occurrence,
                            pass: ctx.cumulative_pass_nr(),
                        });
                        ctx.request_repaint();
                    }
                }
                buttons.count(ui, !term(&self.find_query).is_empty(), self.find_index);
            });
        if !visible || (keys && owns_escape && ctx.input(|i| i.key_pressed(Key::Escape))) {
            self.close_find(ctx);
        }
    }
}

#[cfg(test)]
mod tests;
