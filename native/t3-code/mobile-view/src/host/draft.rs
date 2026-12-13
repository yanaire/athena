//! Local plain-text drafts only. The preview is never part of the persisted text,
//! selection, undo history or an outgoing command.
use super::{Host, Ticket};
use crate::paint::{Colors, wrap};
use egui::{
    Context, Event, FontId, Id, ImeEvent, Key, RawInput, Rect, ScrollArea, Stroke, StrokeKind,
    TextEdit, Ui, UiBuilder, pos2, text_edit::TextEditState, vec2,
};
use std::collections::HashMap;
use t3_mobile_state::{Connection, Detail, Scene, Shell, ThreadKey, timeline::Reader};

#[derive(Default)]
pub(super) struct Drafts {
    pub enabled: bool,
    pub text: HashMap<ThreadKey, String>,
    field: Option<Id>,
    // A native preedit is transient even when Enter confirms it.
    marked: Option<String>,
    measured: f32,
    layout: Option<(egui::Vec2, f32)>,
}

impl Host {
    /// Opt in only on a currently authorized ordinary operator thread. Not a send
    /// capability. The default is off; reacquire the ticket after a change.
    pub fn set_local_draft(&mut self, ticket: &Ticket, enabled: bool) -> bool {
        if !self.current(ticket)
            || self.suspended
            || self.covered
            || !self.binding.is_some_and(|b| {
                b.audience == Some(Reader::Operator)
                    && b.connection == Connection::Connected
                    && b.shell == Shell::Live
                    && b.detail == Detail::Live
            })
        {
            return false;
        }
        if self.drafts.enabled != enabled {
            self.rotate();
            self.drafts.enabled = enabled;
        }
        true
    }

    /// The committed text of the currently visible editor, never a preedit or
    /// another thread's stored draft. This does not submit or clear the text.
    pub fn local_draft(&self, ticket: &Ticket) -> Option<&str> {
        if !self.current(ticket) || !self.drafts.enabled || self.drafts.field.is_none() {
            return None;
        }
        let Scene::Thread(key, _) = self.scene() else {
            return None;
        };
        Some(self.drafts.text.get(key).map_or("", String::as_str))
    }
}

impl Drafts {
    pub fn detach(&mut self, ctx: &Context) {
        self.enabled = false;
        self.hide(ctx);
    }
    pub fn hide(&mut self, ctx: &Context) {
        self.marked = None;
        self.measured = 0.;
        self.layout = None;
        if let Some(id) = self.field.take() {
            ctx.memory_mut(|m| m.surrender_focus(id));
            ctx.data_mut(|d| d.remove::<TextEditState>(id));
        }
    }

    /// One pre-processing pass per RawInput (not per egui layout pass).
    /// A bridge must enqueue each native edit revision exactly once. Identical
    /// consecutive text alone is not evidence of a duplicate edit.
    pub fn prepare(&mut self, ctx: &Context, input: &mut RawInput) {
        if !self.field.is_some_and(|id| ctx.memory(|m| m.has_focus(id))) {
            self.marked = None;
            input.events.retain(|e| !matches!(e, Event::Ime(_)));
            return;
        }
        let confirming = self.preview().is_some()
            || input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Ime(ImeEvent::Preedit(_) | ImeEvent::Commit(_))
                )
            });
        input.events.retain_mut(|event| {
            match event {
                Event::Ime(ImeEvent::Enabled) => self.marked = Some(String::new()),
                Event::Ime(ImeEvent::Preedit(text)) => self.marked = Some(std::mem::take(text)),
                Event::Ime(ImeEvent::Disabled) => self.marked = None,
                Event::Ime(ImeEvent::Commit(text)) => {
                    // Reject stray commits, including those after cancel or rebind.
                    if self.marked.take().is_some() && !text.is_empty() {
                        *event = Event::Text(std::mem::take(text));
                        return true;
                    }
                }
                Event::Key {
                    key: Key::Escape, ..
                } if confirming => self.marked = None,
                Event::Key {
                    key: Key::Enter, ..
                } if confirming => {}
                Event::Key {
                    key:
                        Key::Backspace
                        | Key::Delete
                        | Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowDown
                        | Key::ArrowUp,
                    ..
                } if self.preview().is_some() => {}
                _ => return true,
            }
            false
        });
    }

    fn preview(&self) -> Option<&str> {
        self.marked.as_deref().filter(|s| !s.is_empty())
    }

    /// Return the feed allocation and dock in logical points. Leave room for
    /// navigation even with a soft-keyboard inset or a two-line thread heading.
    pub fn regions(&self, bounds: Rect, scale: f32) -> Option<(Rect, Rect)> {
        if !self.enabled || !bounds.is_finite() || bounds.width() < 200. || bounds.height() < 240. {
            return None;
        }
        let limit = (bounds.height() - 140.).min(176.);
        let height = (self.measured.max(22. * scale) + 24.).clamp(54., limit);
        let dock = Rect::from_min_max(
            pos2(bounds.left() + 12., bounds.bottom() - height - 8.),
            pos2(bounds.right() - 12., bounds.bottom() - 8.),
        );
        let feed = Rect::from_min_max(bounds.min, pos2(bounds.right(), dock.top() - 6.));
        Some((feed, dock))
    }

    pub fn show(&mut self, ui: &mut Ui, key: &ThreadKey, rect: Rect, scale: f32) {
        let colors = Colors::new(ui);
        let id = ui.make_persistent_id(("draft", key));
        self.field = Some(id);
        let focused = ui.memory(|m| m.has_focus(id));
        let border = if focused {
            Stroke::new(1.5_f32, colors.accent)
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        let surface = ui.painter_at(rect);
        surface.rect(
            rect,
            27,
            ui.visuals().extreme_bg_color,
            border,
            StrokeKind::Inside,
        );
        // Keep the input dock still as each syllable is composed. A 44pt
        // target on the empty row doesn't require a second keyboard Tab stop.
        let body = rect.shrink2(vec2(10., 5.));
        let preview = self.marked.as_deref().filter(|mark| !mark.is_empty());
        let mut inside = ui.new_child(UiBuilder::new().id_salt(("edit", key)).max_rect(body));
        inside.shrink_clip_rect(body);
        inside.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let layout = (body.size(), scale);
        let reflow = self.layout.replace(layout) != Some(layout);
        let text = self.text.entry(key.clone()).or_default();
        let field = ScrollArea::vertical()
            .id_salt("draft-lines")
            .animated(false)
            .auto_shrink([false, false])
            .min_scrolled_height(1.)
            .show(&mut inside, |ui| {
                let edit = TextEdit::multiline(text)
                    .id(id)
                    .frame(false)
                    .margin(egui::Margin::symmetric(6, 5))
                    .min_size(vec2(ui.available_width(), body.height()))
                    .desired_width(ui.available_width())
                    .desired_rows(1)
                    .font(FontId::proportional(16. * scale))
                    .hint_text(if preview.is_none() {
                        "Ask anything"
                    } else {
                        ""
                    })
                    .show(ui);
                // TextEdit normally scrolls only for edits and selection changes.
                // A soft keyboard resize or larger text can move the same caret
                // outside that viewport. Do not snap back on ordinary scrolling.
                if reflow
                    && edit.response.has_focus()
                    && let Some(range) = edit.cursor_range
                {
                    let caret = edit
                        .galley
                        .pos_from_cursor(range.primary)
                        .translate(edit.galley_pos.to_vec2());
                    ui.scroll_to_rect(caret.expand2(vec2(0., 5.)), None);
                }
                edit
            });
        let edit = field.inner;
        let measured = edit.galley.size().y;
        if edit.response.has_focus()
            && let Some(mark) = preview
        {
            paint_preedit(ui, &edit, mark, rect, scale);
        }
        if (measured - self.measured).abs() >= 0.5 {
            self.measured = measured;
            ui.ctx().request_repaint();
        }
        if !edit.response.has_focus() {
            self.marked = None;
        }
        if text.is_empty() {
            self.text.remove(key);
        }
    }
}

// Paint only. Passing marked text to TextEdit would prematurely put it in
// the committed string, selection, undo history, or accessibility text.
fn paint_preedit(
    ui: &Ui,
    edit: &egui::text_edit::TextEditOutput,
    mark: &str,
    dock: Rect,
    scale: f32,
) {
    let Some(range) = edit.cursor_range else {
        return;
    };
    let caret = edit
        .galley
        .pos_from_cursor(range.primary)
        .translate(edit.galley_pos.to_vec2());
    let color = Colors::new(ui).accent;
    let label = wrap(
        ui.painter(),
        mark,
        16. * scale,
        dock.width() - 32.,
        color,
        1,
    );
    let inline = Rect::from_min_size(
        pos2(caret.right() + 2., caret.center().y - label.size().y / 2.),
        label.size(),
    );
    let visible = edit.text_clip_rect.intersect(dock.shrink2(vec2(10., 5.)));
    if range.is_empty()
        && range.primary.index == edit.galley.end().index
        && visible.contains_rect(inline)
    {
        ui.painter_at(visible).galley(inline.min, label, color);
    } else {
        // In the middle of a line and near clipped edges, never obscure the
        // user's existing characters or move the transcript for a preedit.
        let width = (label.size().x + 20.).min(dock.width());
        let height = label.size().y + 10.;
        let left = (caret.left() - 10.).clamp(dock.left(), (dock.right() - width).max(dock.left()));
        let rect = Rect::from_min_size(pos2(left, dock.top() - height - 4.), vec2(width, height));
        let p = ui.painter_at(rect);
        p.rect(
            rect,
            9,
            ui.visuals().extreme_bg_color,
            Stroke::new(1_f32, color),
            StrokeKind::Inside,
        );
        p.galley(rect.min + vec2(10., 5.), label, color);
    }
}
