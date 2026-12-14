//! A local-only file option for a typed @ token. This is NOT the full
//! mentions picker: threads, environments and models outrank files in T3.
//! Never make a path the default or send/attach anything on selection.
use super::*;
use crate::locale::tr;
use egui::{Event, Id, Rect, text_edit::TextEditOutput};
use std::time::Duration;

mod markdown;

pub(super) fn terminal_file(text: &str) -> bool {
    markdown::terminal_file(text)
}
mod popup;
#[cfg(test)]
mod tests;

const LIMIT: usize = 80;
const DELAY: f64 = 0.120;

enum Phase {
    Delay(f64),
    Waiting(u64),
    Ready(Vec<Entry>),
    Blocked,
}
struct Entry {
    path: String,
    directory: bool,
}

fn entries(data: &Value) -> Option<Vec<Entry>> {
    let rows = data["entries"].as_array()?;
    if rows.len() > LIMIT {
        return None;
    }
    Some(
        rows.iter()
            .filter_map(|e| {
                let path = e["path"].as_str()?;
                if !markdown::safe(path) || rows.iter().filter(|r| r["path"] == path).count() != 1 {
                    return None;
                }
                Some(Entry {
                    path: path.into(),
                    directory: match e["kind"].as_str()? {
                        "file" => false,
                        "directory" => true,
                        _ => return None,
                    },
                })
            })
            .collect(),
    )
}

struct Menu {
    editor: Id,
    key: Id,
    owner: Option<Id>,
    frame: u64,
    phase: Phase,
    selected: Option<usize>,
    bounds: Rect,
    visible: Vec<(usize, Rect)>,
}

#[derive(Default, Clone, Copy)]
enum Action {
    #[default]
    None,
    Move(bool),
    Pick,
    Cancel,
}

#[derive(Default)]
pub(crate) struct Completion {
    menu: Option<Menu>,
    action: Action,
}

impl Completion {
    fn receive(&mut self, serial: u64, owner: Option<Id>, result: Option<&Value>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if matches!(menu.phase,Phase::Waiting(n) if n==serial) {
            menu.phase = result
                .filter(|_| owner.is_some() && menu.owner == owner)
                .and_then(entries)
                .map_or(Phase::Blocked, Phase::Ready);
        }
    }

    // Before take_send and TextEdit. A paste or second edit in the same
    // frame as Enter must not commit an unseen option, or send the draft.
    pub(crate) fn before(&mut self, ctx: &Context, editor: Id, text: &str) {
        self.action = Action::None;
        if !ctx.memory(|m| {
            m.has_focus(editor) || (m.focused().is_none() && m.had_focus_last_frame(editor))
        }) || !ctx.input(|i| i.focused)
        {
            return;
        }
        let offered = self.menu.as_ref().is_some_and(|m| m.editor == editor);
        if !offered {
            if !ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Tab)) {
                return;
            }
            // Paste at the caret, not necessarily the end of the draft.
            let start = egui::TextEdit::load_state(ctx, editor)
                .and_then(|s| s.cursor.char_range())
                .map_or_else(
                    || text.chars().count(),
                    |r| r.primary.index.min(r.secondary.index),
                );
            let mut boundary = start == 0
                || text
                    .chars()
                    .nth(start - 1)
                    .is_some_and(markdown::whitespace);
            let active = markdown::detect(text, start).is_some();
            if !ctx.input(|i| {
                i.events.iter().any(|event| {
                    if let Event::Text(v) | Event::Paste(v) = event {
                        return active
                            || v.chars().any(|c| {
                                let at = boundary && c == '@';
                                boundary = markdown::whitespace(c);
                                at
                            });
                    }
                    false
                })
            }) {
                return;
            }
        }
        let mut refocus = false;
        ctx.input_mut(|i| {
            let mut n = 0;
            i.events.retain(|event| {
                if let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } = event
                {
                    n += 1;
                    let plain = *modifiers == Modifiers::NONE;
                    let action = match key {
                        Key::Enter if !modifiers.shift && !modifiers.alt => Action::Pick,
                        Key::Tab if plain => {
                            refocus = true;
                            Action::Pick
                        }
                        Key::Escape if offered && plain => {
                            refocus = true;
                            Action::Cancel
                        }
                        Key::ArrowUp | Key::ArrowDown if offered && plain => {
                            Action::Move(*key == Key::ArrowDown)
                        }
                        _ => return true,
                    };
                    if !repeat && plain && offered {
                        self.action = action;
                    }
                    return false;
                }
                if matches!(
                    event,
                    Event::Cut
                        | Event::Text(_)
                        | Event::Paste(_)
                        | Event::Ime(_)
                        | Event::PointerButton { .. }
                ) {
                    n += 1;
                }
                true
            });
            if n != 1 {
                self.action = Action::None;
            }
        });
        if refocus {
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(editor);
            });
        }
    }

    // Only observe a live typing event: reopening a saved draft must never
    // query files. Results are scoped to one exact edit, caret and checkout.
    fn after(
        &mut self,
        output: &TextEditOutput,
        text: &mut String,
        owner: Option<Id>,
        busy: bool,
    ) -> Option<String> {
        let field = &output.response;
        let ctx = &field.ctx;
        let prior = self.menu.take();
        let action = std::mem::take(&mut self.action);
        if !field.interact_rect.is_positive()
            || !ctx.input(|i| i.focused)
            || matches!(action, Action::Cancel)
        {
            return None;
        }
        // TextEdit omits cursor_range while an option holds the pointer.
        // Require its actual stored collapsed selection, never assume the end.
        let current = output
            .cursor_range
            .or_else(|| output.state.cursor.char_range())
            .filter(|r| r.is_empty())?;
        let caret = current.primary.index;
        let trigger = markdown::detect(text, caret)?;
        let key = Id::new(("file-option", field.id, text.as_str(), caret));
        let frame = ctx.cumulative_frame_nr();
        let prior = prior.filter(|m| m.key == key && m.frame.saturating_add(1) >= frame);
        let pointer = prior.as_ref().is_some_and(|m| {
            ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|p| m.bounds.contains(p))
                    && (i.pointer.primary_down() || i.pointer.primary_released())
            })
        });
        if !field.has_focus() && !pointer {
            return None;
        }
        let typed = field.changed()
            && ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        Event::Text(_)
                            | Event::Paste(_)
                            | Event::Ime(egui::ImeEvent::Commit(_))
                            | Event::Key {
                                key: Key::Backspace | Key::Delete,
                                pressed: true,
                                ..
                            }
                    )
                })
            });
        let now = ctx.input(|i| i.time);
        let mut menu = match prior {
            Some(previous) => previous,
            None if typed => Menu {
                editor: field.id,
                key,
                owner,
                frame,
                phase: Phase::Delay(now + DELAY),
                selected: None,
                bounds: Rect::NOTHING,
                visible: Vec::new(),
            },
            None => return None,
        };
        menu.frame = frame;
        if owner.is_none() || owner != menu.owner {
            menu.phase = Phase::Blocked;
            menu.selected = None;
        }
        let mut request = None;
        if let Phase::Delay(until) = menu.phase {
            if now < until {
                ctx.request_repaint_after(Duration::from_secs_f64(until - now));
            } else if !busy {
                request = Some(trigger.bounded().to_owned());
            }
        }
        if let Some(path) = menu.draw(field, action, pointer) {
            // Picking a result is one editor command, not part of the typing
            // burst that produced the query or the text typed after it.
            let edit = trigger.replacement(text, &path);
            replace_path(
                ctx,
                field.id,
                output.state.clone(),
                text,
                current,
                edit,
                now,
            );
            return None;
        }
        if pointer {
            field.request_focus();
        }
        self.menu = Some(menu);
        request
    }
    fn submitted(&mut self, serial: u64) {
        if let Some(m) = &mut self.menu
            && matches!(m.phase, Phase::Delay(_))
        {
            m.phase = Phase::Waiting(serial);
        }
    }
}

fn replace_path(
    ctx: &egui::Context,
    editor: Id,
    mut state: egui::text_edit::TextEditState,
    text: &mut String,
    current: egui::text::CCursorRange,
    (range, replacement, caret): (std::ops::Range<usize>, String, usize),
    now: f64,
) {
    let mut history = state.undoer();
    history.add_undo(&(current, text.clone()));
    text.replace_range(range, &replacement);
    let next = egui::text::CCursorRange::one(egui::text::CCursor::new(caret));
    let inserted = (next, text.clone());
    // Unlike add_undo alone, feeding the change also invalidates a
    // stale redo branch. Use only this editor's existing undo stack.
    history.feed_state(now, &inserted);
    history.add_undo(&inserted);
    state.set_undoer(history);
    state.cursor.set_char_range(Some(next));
    egui::TextEdit::store_state(ctx, editor, state);
    ctx.memory_mut(|m| m.request_focus(editor));
    ctx.request_repaint();
}

// A Files menu has no authority to replace or append to existing text.
// Require the live editor's own empty cursor and reuse its Undo stack.
fn fill_empty(ctx: &egui::Context, editor: Id, text: &mut String, mut link: String) -> bool {
    if !text.is_empty() || link.is_empty() {
        return false;
    }
    let Some(state) = egui::TextEdit::load_state(ctx, editor) else {
        return false;
    };
    let current = state
        .cursor
        .char_range()
        .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(0)));
    if !current.is_empty() || current.primary.index != 0 {
        return false;
    }
    link.push(' ');
    let end = link.chars().count();
    replace_path(
        ctx,
        editor,
        state,
        text,
        current,
        (0..0, link, end),
        ctx.input(|i| i.time),
    );
    true
}

impl App {
    pub(crate) fn place_menu_mention(&mut self, ctx: &egui::Context, link: String) {
        let editor = composer_id(&self.thread);
        if fill_empty(ctx, editor, &mut self.draft.text, link) {
            self.commands.composer_focus = true;
        }
    }
    // This adapter is exclusive to the local desktop NativeHost. The owner
    // clock is an invalidation fence, NOT proof of remote filesystem access.
    // Workspace::call still validates the cwd against its granted roots.
    pub(crate) fn path_owner(&self) -> Option<Id> {
        let target = self.command_target()?;
        let project = self.settings.ready_checkout(&target)?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock)
            || self.tools.panel == Panel::Device
            || self.jobs.busy(Job::Guest)
            || self.jobs.busy(Job::Rewind)
            || [target.row, &target.detail["thread"]].iter().any(|t| {
                !t["guestShare"].is_null()
                    || matches!(s(&t["handoff"], "state"), "departing" | "departed")
            })
        {
            return None;
        }
        Some(Id::new((
            target.env,
            target.project,
            s(project, "workspaceRoot"),
            target.thread,
            target.generation,
            &target.row["worktreePath"],
            clock,
            &self.config["managedPolicy"],
            &self.provider,
            &self.model,
            &self.draft.attachments,
        )))
    }

    pub(crate) fn valid_mention_path(path: &str) -> bool {
        markdown::safe(path) && !path.contains('\u{fffd}')
    }

    pub(crate) fn file_mention(path: &str) -> Option<String> {
        Self::valid_mention_path(path).then(|| markdown::link(path))
    }

    pub(crate) fn path_reply(&mut self, serial: u64, data: Option<&Value>) {
        let owner = self.path_owner();
        self.commands.paths.receive(serial, owner, data);
    }

    pub(crate) fn path_command_menu(&mut self, output: &TextEditOutput) {
        let ctx = &output.response.ctx;
        if self.commands.ime_owner.is_some()
            || self.commands.palette
            || self.commands.picker.open()
            || self.settings.visible
            || self.rename.is_some()
            || self.stash_open
            || self.sending.is_some()
            || self.jobs.busy(Job::Attachment)
            || self.voice.busy()
            || egui::Popup::is_any_open(ctx)
        {
            self.commands.paths = Completion::default();
            return;
        }
        if self.commands.paths.menu.is_none() && !output.response.changed() {
            return;
        }
        let owner = self.path_owner();
        if let Some(query) = self.commands.paths.after(
            output,
            &mut self.draft.text,
            owner,
            self.jobs.busy(Job::ComposerPath),
        ) && owner.is_some()
            && owner == self.path_owner()
        {
            self.load(
                Job::ComposerPath,
                "projects.searchEntries",
                json!({
                    "cwd":self.cwd(),"query":query,"limit":LIMIT,
                }),
            );
            self.commands.paths.submitted(self.jobs.last_issued());
        }
    }
}
