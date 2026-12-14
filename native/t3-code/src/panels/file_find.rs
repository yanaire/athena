//! Search the visible source editor, including unsaved changes, without switching
//! to the project search or replacing the document's cursor or undo history.
use super::{Panel, Tools};
use crate::locale::tr;
use egui::{Context, Id, Key, Response, Ui, text_edit::TextEditState};
use std::ops::Range;

// A scoped button cannot wrap onto the next row on its own: egui gives
// the child UI the parent's remaining width first. Move the whole action
// before creating its child so an English or Korean label never goes vertical.
fn label_width(ui: &Ui, text: &str, style: egui::TextStyle) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            style.resolve(ui.style()),
            ui.visuals().text_color(),
        )
        .size()
        .x
        .ceil()
}

fn button_width(ui: &Ui, text: &str) -> f32 {
    label_width(ui, text, egui::TextStyle::Button) + 2. * ui.spacing().button_padding.x + 2.
}

pub(super) fn reserve_action(ui: &mut Ui, label: &str) {
    let remaining = ui
        .available_width()
        .min(ui.clip_rect().right() - ui.cursor().left());
    if remaining < button_width(ui, label) && ui.cursor().left() > ui.max_rect().left() + 1. {
        ui.end_row();
    }
}

fn search_width(ui: &Ui) -> (f32, bool) {
    let available = ui
        .available_width()
        .min(ui.clip_rect().right() - ui.cursor().left());
    let buttons = [
        tr("Previous", "이전"),
        tr("Next", "다음"),
        tr("Close", "닫기"),
    ]
    .iter()
    .map(|label| button_width(ui, label))
    .sum::<f32>();
    let rest = buttons
        + 4. * ui.spacing().item_spacing.x
        + label_width(ui, "99 / 99", egui::TextStyle::Body);
    // TextEdit's desired width excludes its horizontal margin. Prefer a full
    // search line followed by the controls to a field too short to read.
    let usable = (available - 10.).max(1.);
    if usable - rest < 96. {
        (usable, true)
    } else {
        (usable - rest, false)
    }
}

#[derive(Default)]
pub(super) struct FileFind {
    editor: Option<Id>,
    shown: bool,
    input: Option<Search>,
    restore: bool,
}

// Only the focused widget's opaque id survives a document switch for one pass.
// It can suppress an old shortcut, but cannot reopen a new editor.
fn slot(ctx: &Context) -> Id {
    Id::new(("focused-file-find-control", ctx.viewport_id()))
}

fn remember(ui: &Ui, response: &Response) {
    if response.enabled() && response.has_focus() && ui.is_rect_visible(response.interact_rect) {
        let stamp = (ui.ctx().cumulative_pass_nr(), response.id);
        let key = slot(ui.ctx());
        ui.data_mut(|d| d.insert_temp(key, stamp));
    }
}

impl Tools {
    pub(crate) fn owns_file_find_keys(&self, ctx: &Context) -> bool {
        let key = slot(ctx);
        let previous = ctx.data(|d| d.get_temp::<(u64, Id)>(key));
        previous.is_some_and(|(pass, id)| {
            pass.checked_add(1) == Some(ctx.cumulative_pass_nr()) && ctx.memory(|m| m.has_focus(id))
        })
    }

    pub(crate) fn focus_file_find(&mut self, ctx: &Context) -> bool {
        let Some(editor) = self.file_find.editor else {
            return false;
        };
        if self.panel != Panel::Files
            || self.file_owner.is_none()
            || self.reset_file_editor
            || self.file.is_empty()
            || !ctx.input(|i| i.focused)
            || !self.owns_file_find_keys(ctx)
        {
            return false;
        }
        self.file_find.focus(ctx, editor);
        true
    }
}

impl FileFind {
    pub(super) fn finish(&mut self, active: bool) {
        if !active || !std::mem::take(&mut self.shown) {
            *self = Self::default();
        }
    }

    fn focus(&mut self, ctx: &Context, editor: Id) {
        let input = self.input.get_or_insert_with(|| Search {
            id: editor.with(("find", ctx.cumulative_pass_nr())),
            state: None,
            query: String::new(),
            index: 0,
            count: 0,
            range: None,
            focus: false,
            refresh: false,
            reveal: false,
        });
        input.focus = true;
    }

    pub(super) fn button(&mut self, ui: &mut Ui, editor: Id, fresh: bool) {
        let title = tr("Find in file", "파일 안에서 찾기");
        reserve_action(ui, title);
        let response = ui
            .push_id(("file-find", editor), |ui| {
                ui.add_enabled(!fresh, egui::Button::new(title))
            })
            .inner;
        remember(ui, &response);
        if response.clicked() {
            self.focus(ui.ctx(), editor);
        }
    }

    pub(super) fn bar(&mut self, ui: &mut Ui, editor: Id, text: &str) {
        if let Some(input) = self.input.as_mut()
            && ui.push_id(input.id, |ui| input.show(ui, text)).inner
        {
            ui.memory_mut(|m| m.surrender_focus(input.id));
            self.input = None;
            self.restore = self.editor == Some(editor);
        }
    }

    pub(super) fn edited(&mut self) {
        if let Some(input) = self.input.as_mut() {
            input.refresh = true;
            input.reveal = false;
            input.range = None;
        }
    }

    pub(super) fn revealing(&self) -> bool {
        self.input
            .as_ref()
            .is_some_and(|s| s.reveal && s.range.is_some())
    }

    pub(super) fn highlight(
        &mut self,
        ui: &Ui,
        edit: &egui::text_edit::TextEditOutput,
        editable: bool,
    ) -> Option<egui::Pos2> {
        self.shown = true;
        self.editor = Some(edit.response.id);
        if std::mem::take(&mut self.restore) && editable {
            edit.response.request_focus();
        }
        if editable {
            remember(ui, &edit.response);
        }
        let input = self.input.as_mut()?;
        if input.refresh {
            ui.ctx().request_repaint();
        }
        let reveal = std::mem::take(&mut input.reveal);
        let range = input.range.as_ref()?;
        let clip = edit.text_clip_rect.intersect(ui.clip_rect());
        let painter = ui.painter().with_clip_rect(clip);
        let mut offset = 0;
        let mut target = None;
        for row in &edit.galley.rows {
            if range.end <= offset {
                break;
            }
            let len = row.char_count_excluding_newline();
            let start = range.start.saturating_sub(offset);
            let end = range.end.saturating_sub(offset).min(len);
            if start < end {
                let rect = egui::Rect::from_min_max(
                    row.pos + egui::vec2(row.x_offset(start), 0.),
                    row.pos + egui::vec2(row.x_offset(end), row.size.y),
                );
                if reveal && target.is_none() {
                    target = Some(rect.min);
                }
                let area = rect.translate(edit.galley_pos.to_vec2());
                if clip.intersects(area) {
                    painter.rect_filled(
                        area,
                        1.,
                        egui::Color32::from_rgba_unmultiplied(255, 173, 0, 83),
                    );
                }
            }
            offset += row.char_count_including_newline();
        }
        target
    }
}

struct Search {
    id: Id,
    focus: bool,
    refresh: bool,
    reveal: bool,
    query: String,
    index: usize,
    count: usize,
    range: Option<Range<usize>>,
    // Keep the search editor's history with this visit only. Dropping a
    // Tools instance must drop even a hidden field's undo stack.
    state: Option<TextEditState>,
}

impl Search {
    fn show(&mut self, ui: &mut Ui, text: &str) -> bool {
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            let id = self.id;
            let (escape, mut step) = self.keys(ui.ctx());
            if let Some(state) = self.state.take() {
                state.store(ui.ctx(), id);
            }
            let (width, stack) = search_width(ui);
            let mut edit = egui::TextEdit::singleline(&mut self.query)
                .id(id)
                .hint_text(tr("Find in file", "파일 안에서 찾기"))
                .return_key(None)
                .desired_width(width)
                .show(ui);
            ui.data_mut(|d| d.remove::<TextEditState>(id));
            if std::mem::take(&mut self.focus) {
                edit.response.request_focus();
                edit.state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(self.query.chars().count()),
                    )));
            }
            self.state = Some(edit.state);
            remember(ui, &edit.response);
            if edit.response.changed() || self.refresh {
                self.refresh = false;
                self.reveal = edit.response.changed();
                self.select(text, 0);
            }
            if stack {
                ui.end_row();
            }
            let any = self.count > 0;
            reserve_action(ui, tr("Previous", "이전"));
            if ui
                .add_enabled(any, egui::Button::new(tr("Previous", "이전")))
                .clicked()
            {
                step = -1;
            }
            reserve_action(ui, tr("Next", "다음"));
            if ui
                .add_enabled(any, egui::Button::new(tr("Next", "다음")))
                .clicked()
            {
                step = 1;
            }
            reserve_action(ui, tr("Close", "닫기"));
            close = ui.button(tr("Close", "닫기")).clicked() || escape;
            if !close && any && step != 0 {
                let index = if step > 0 {
                    (self.index + 1) % self.count
                } else {
                    (self.index + self.count - 1) % self.count
                };
                self.select(text, index);
                self.reveal = true;
                edit.response.request_focus();
            }
            if !self.query.is_empty() {
                let status = format!("{} / {}", if any { self.index + 1 } else { 0 }, self.count);
                let remaining = ui
                    .available_width()
                    .min(ui.clip_rect().right() - ui.cursor().left());
                if remaining < label_width(ui, &status, egui::TextStyle::Body) + 1. {
                    ui.end_row();
                }
                ui.add(egui::Label::new(status).extend());
            }
        });
        close
    }

    fn keys(&self, ctx: &Context) -> (bool, i8) {
        let (focused, was) = ctx.memory(|m| (m.focused(), m.had_focus_last_frame(self.id)));
        // egui gives up focus when Escape is pressed, before widgets run.
        if self.focus || (focused != Some(self.id) && !(focused.is_none() && was)) {
            return (false, 0);
        }
        ctx.input_mut(|i| {
            let mut action = None;
            for event in &i.events {
                match event {
                    egui::Event::Key {
                        pressed: true,
                        repeat: false,
                        key,
                        modifiers,
                        ..
                    } if action.is_none() => {
                        action = match key {
                            Key::Escape if modifiers.is_none() => Some((true, 0)),
                            Key::Enter if focused == Some(self.id) => {
                                if modifiers.is_none() {
                                    Some((false, 1))
                                } else if *modifiers == egui::Modifiers::SHIFT {
                                    Some((false, -1))
                                } else {
                                    return (false, 0);
                                }
                            }
                            _ => return (false, 0),
                        };
                    }
                    egui::Event::Key { pressed: true, .. }
                    | egui::Event::Ime(_)
                    | egui::Event::Text(_)
                    | egui::Event::Paste(_)
                    | egui::Event::PointerButton { .. } => return (false, 0),
                    _ => {}
                }
            }
            if !i.focused || action.is_none() {
                return (false, 0);
            }
            // Exactly one plain Escape or (Shift+)Enter; retain releases.
            i.events
                .retain(|e| !matches!(e, egui::Event::Key { pressed: true, .. }));
            action.unwrap_or_default()
        })
    }

    // Stream Unicode scalar offsets, not byte offsets or wrapped row numbers.
    // The prefix table is query-sized even if every character is a match.
    fn select(&mut self, text: &str, index: usize) {
        self.count = 0;
        self.index = index;
        self.range = None;
        if self.query.is_empty()
            || (self.query.len() > text.len() && self.query.chars().count() > text.chars().count())
        {
            return;
        }
        let fold = |c: char| {
            let mut lower = c.to_lowercase();
            let first = lower.next().unwrap_or(c);
            if lower.next().is_some() { c } else { first }
        };
        let key: Vec<_> = self.query.chars().map(fold).collect();
        let mut prefix = vec![0; key.len()];
        let advance = |mut n: usize, ch: char, table: &[usize]| {
            while n > 0 && key[n] != ch {
                n = table[n - 1];
            }
            n + usize::from(key[n] == ch)
        };
        for i in 1..key.len() {
            prefix[i] = advance(prefix[i - 1], key[i], &prefix);
        }
        let mut n = 0;
        for (i, ch) in text.chars().map(fold).enumerate() {
            n = advance(n, ch, &prefix);
            if n == key.len() {
                if self.count == index {
                    self.range = Some(i + 1 - n..i + 1);
                }
                self.count += 1;
                n = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_file_headers_keep_localized_actions_and_counts_on_one_line_each() {
        use crate::locale::{Language, activate};
        for lang in [Language::English, Language::Korean] {
            activate(lang);
            for width in [245., 336., 568.] {
                let ctx = Context::default();
                crate::theme::apply(&ctx, false, [61, 91, 203]);
                let mut pane = Tools::default();
                let editor = Id::new("headers");
                pane.file_find.focus(&ctx, editor);
                let input = pane.file_find.input.as_mut().unwrap();
                input.query = "Z".into();
                input.refresh = true;
                let screen =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width + 16., 520.));
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.allocate_space(egui::vec2(width - 22., 26.));
                                pane.wrap_button(ui, editor);
                                pane.file_find.button(ui, editor, false);
                            });
                            ui.separator();
                            pane.file_find.bar(ui, editor, "Z Z");
                        });
                    },
                );
                for caption in [
                    tr("Disable word wrap", "자동 줄바꿈 끄기"),
                    tr("Find in file", "파일 안에서 찾기"),
                    tr("Previous", "이전"),
                    tr("Next", "다음"),
                    tr("Close", "닫기"),
                    "1 / 2",
                ] {
                    let (text, clip) = out
                        .shapes
                        .iter()
                        .find_map(|p| match &p.shape {
                            egui::epaint::Shape::Text(t) if t.galley.text() == caption => {
                                Some((t, p.clip_rect))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing {caption} at {width}"));
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    assert_eq!(text.galley.rows.len(), 1, "{caption} at {width}");
                    assert!(
                        clip.intersect(screen).expand(1.).contains_rect(rect),
                        "{caption} at {width}: {rect:?} vs {clip:?}"
                    );
                }
            }
        }
        activate(Language::English);
    }

    #[test]
    fn source_occurrences_use_nonoverlapping_unicode_cursor_offsets() {
        let mut find = FileFind::default();
        find.focus(&Context::default(), Id::new("test-editor"));
        let input = find.input.as_mut().unwrap();
        let text = "🙂가가가가가\r\nABABA.a";
        input.query = "가가".into();
        input.select(text, 1);
        assert_eq!((input.count, input.range.clone()), (2, Some(3..5)));
        input.query = "aba".into();
        input.select(text, 0);
        assert_eq!((input.count, input.range.clone()), (1, Some(8..11)));
        input.query = ".".into();
        input.select(text, 0);
        assert_eq!((input.count, input.range.clone()), (1, Some(13..14)));
        input.query = "K".into();
        input.select("k", 0);
        assert_eq!((input.count, input.range.clone()), (1, Some(0..1)));
        input.query = "very long paste ".repeat(4096);
        input.select(text, 0);
        assert_eq!(input.query.len(), 16 * 4096);
        assert_eq!((input.count, input.range.clone()), (0, None));
        input.query.clear();
        input.select(text, 0);
        assert_eq!((input.count, input.range.clone()), (0, None));
    }

    #[test]
    fn the_query_belongs_to_one_visible_visit() {
        let mut find = FileFind::default();
        let ctx = Context::default();
        let id = Id::new("test-document");
        find.focus(&ctx, id);
        let input = find.input.as_mut().unwrap();
        input.query = "hit".into();
        input.select("hit", 0);
        input.reveal = true;
        assert!(find.revealing());
        find.edited();
        assert!(!find.revealing());
        find.shown = true;
        find.finish(true);
        assert_eq!(find.input.as_ref().unwrap().query, "hit");
        find.finish(true);
        assert!(find.input.is_none());
        find.focus(&ctx, id);
        assert!(find.input.as_ref().unwrap().query.is_empty());
        find.shown = true;
        find.finish(false);
        assert!(find.input.is_none());
    }
}
