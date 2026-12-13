//! This filters only the visible section names. Do not search personal fields,
//! share the keybinding query or issue a navigation while editing.
use super::{Icon, Id, LABELS, Sense, Ui, WidgetInfo, WidgetType, clicked, font, theme, tr, vec2};
use egui::{Context, Event, ImeEvent, Key, Modifiers, Rect, TextEdit, Vec2};

fn id() -> Id {
    Id::new("preferences-section-filter")
}

#[derive(Clone, Default)]
struct Input {
    query: String,
    page: usize,
    composing: bool,
    blocked_press: bool,
}

pub(in crate::settings) fn clear(ctx: &Context) {
    let field = id();
    if ctx.data_mut(|d| d.remove_temp::<Input>(field)).is_some() {
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field));
        ctx.memory_mut(|m| m.surrender_focus(field));
    }
}

pub(super) struct Filter {
    needle: String,
    pub(super) blocked: bool,
    pub(super) changed: bool,
}

impl Filter {
    pub(super) fn matches(&self, tab: usize) -> bool {
        let (en, ko) = LABELS[tab];
        self.needle.is_empty()
            || en.to_ascii_lowercase().contains(&self.needle)
            || ko.contains(&self.needle)
    }
}

pub(super) fn show(ui: &mut Ui, active: usize) -> Filter {
    let field = id();
    let mut state = ui.data(|d| d.get_temp::<Input>(field)).unwrap_or_default();
    if state.page != active {
        clear(ui.ctx());
        state = Input {
            page: active,
            ..Default::default()
        };
    }
    let owned = ui.memory(|m| m.has_focus(field) || m.had_focus_last_frame(field));
    let (reserved, down, repeat) = ui.input(|i| {
        let mut reserved = state.composing || !i.focused;
        let mut repeat = false;
        for event in &i.events {
            match event {
                Event::Ime(ImeEvent::Preedit(text)) => {
                    state.composing = owned && !text.is_empty();
                    reserved |= state.composing;
                }
                Event::Ime(ImeEvent::Disabled) => state.composing = false,
                Event::Ime(ImeEvent::Commit(_)) => {
                    state.composing = false;
                    reserved |= owned;
                }
                Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    repeat: true,
                    ..
                } => repeat = true,
                _ => {}
            }
        }
        (reserved, i.pointer.primary_down(), repeat)
    });
    let mut changed = false;
    if owned
        && (reserved || repeat || !state.query.is_empty())
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
    {
        if !reserved && !repeat {
            state.query.clear();
            changed = true;
        }
        ui.memory_mut(|m| m.request_focus(field));
    }
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
    let mut edit = row;
    edit.min.x += 28.;
    edit.max.x -= 28.;
    let p = ui.painter();
    if ui.memory(|m| m.has_focus(field)) || ui.rect_contains_pointer(row) {
        p.rect_filled(row, 6, theme::surface());
    }
    theme::icon(
        ui,
        row.left_center() + vec2(16., 0.),
        Icon::Search,
        theme::muted(),
    );
    let response = ui.place(
        edit,
        TextEdit::singleline(&mut state.query)
            .id(field)
            .frame(false)
            .font(font(p, 14., true))
            .desired_width(f32::INFINITY)
            .hint_text(tr("Search sections", "항목 검색"))
            .char_limit(96)
            .return_key(None),
    );
    // Enter in this filter never opens a section or submits a form behind it.
    if response.has_focus() {
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    }
    changed |= response.changed();
    if !response.has_focus() {
        state.composing = false;
    }
    // The IME may commit on pointer-down. Its matching release must not open
    // whichever section moved underneath the pointer in the meantime.
    let blocked = reserved || changed || state.blocked_press;
    state.blocked_press = blocked && down;
    if !state.query.is_empty() {
        let close = Rect::from_center_size(row.right_center() - vec2(14., 0.), Vec2::splat(24.));
        let name = tr("Clear search", "검색 지우기");
        let clear = ui
            .interact(close, field.with("clear"), Sense::click())
            .on_hover_text(name);
        clear.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
        if clear.hovered() || clear.has_focus() {
            ui.painter().rect_filled(close, 5, theme::hover_fill());
        }
        theme::icon(ui, close.center(), Icon::Close, theme::muted());
        if !blocked && clicked(&clear) {
            state.query.clear();
            changed = true;
            response.request_focus();
        }
    }
    let needle = state.query.trim().to_ascii_lowercase();
    ui.data_mut(|d| d.insert_temp(field, state));
    Filter {
        needle,
        blocked: blocked || changed,
        changed,
    }
}
