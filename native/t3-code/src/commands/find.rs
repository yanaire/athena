//! Navigation belongs to the focused find field, never to a global Enter.
use super::{Commands, Context, Key, Modifiers, Ui, Value, caption, rows, s, tr};
use egui::{Event, Id};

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

    fn matches<'a>(&self, detail: &'a Value, query: &str) -> Vec<&'a str> {
        let thread = &detail["thread"];
        let query = term(query);
        if query.is_empty()
            || self.thread.trim().is_empty()
            || self.project.trim().is_empty()
            || self.environment.trim().is_empty()
            || thread["id"] != self.thread
            || thread["projectId"] != self.project
            || !self.owns(detail)
            || !self.owns(thread)
        {
            return Vec::new();
        }
        let query = folded(query);
        let rows = rows(detail, "turnItems");
        // Count even non-matching siblings: an ID also found on an earlier
        // non-matching row would make scroll_to_me target the wrong row.
        let mut unique = std::collections::HashMap::new();
        for item in rows {
            unique
                .entry(s(item, "id"))
                .and_modify(|one| *one = false)
                .or_insert(true);
        }
        rows.iter()
            .filter_map(|item| {
                let id = s(item, "id");
                (!id.trim().is_empty()
                    && unique.get(id) == Some(&true)
                    && self.owns(item)
                    && !crate::chat::hidden_queued_turn(detail, item)
                    && folded(s(item, "text")).contains(&query))
                .then_some(id)
            })
            .collect()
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
                .matches(detail, &self.find_query)
                .contains(&jump.row.as_str())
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
        egui::Window::new(tr("Find in thread", "대화에서 찾기"))
            .id(Id::new("대화에서 찾기"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-20., 66.))
            .open(&mut visible)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let intent = if keys { step(ui, editor) } else { None };
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.find_query)
                            .id(editor)
                            .hint_text(tr("Search text", "검색어")),
                    );
                    debug_assert_eq!(editor, field.id);
                    // Escape may have cleared the focused widget at the start of this pass.
                    owns_escape = ui.memory(|m| m.had_focus_last_frame(field.id));
                    if refocus {
                        field.request_focus();
                    }
                    if field.changed() {
                        self.find_index = 0;
                    }
                    let items = visit.matches(detail, &self.find_query);
                    if items.is_empty() {
                        caption(ui, "0 / 0");
                        return;
                    }
                    let previous = ui.small_button(tr("Previous", "이전"));
                    let next = ui.small_button(tr("Next", "다음"));
                    owns_escape |= ui.memory(|m| {
                        m.had_focus_last_frame(previous.id) || m.had_focus_last_frame(next.id)
                    });
                    let mut navigate = field.changed();
                    let clicked = |button: &egui::Response| {
                        if keys {
                            button.clicked()
                        } else {
                            button.clicked_by(egui::PointerButton::Primary)
                        }
                    };
                    if clicked(&previous) || intent == Some(Step::Previous) {
                        self.find_index = (self.find_index + items.len() - 1) % items.len();
                        navigate = true;
                    } else if clicked(&next) || intent == Some(Step::Next) {
                        self.find_index = (self.find_index + 1) % items.len();
                        navigate = true;
                        field.request_focus();
                    }
                    self.find_index = self.find_index.min(items.len() - 1);
                    caption(ui, &format!("{} / {}", self.find_index + 1, items.len()));
                    if navigate {
                        self.find_jump = Some(Jump {
                            visit: visit.clone(),
                            row: items[self.find_index].to_owned(),
                            pass: ctx.cumulative_pass_nr(),
                        });
                        ctx.request_repaint();
                    }
                });
            });
        if !visible || (keys && owns_escape && ctx.input(|i| i.key_pressed(Key::Escape))) {
            self.close_find(ctx);
        }
    }
}

#[cfg(test)]
mod tests;
