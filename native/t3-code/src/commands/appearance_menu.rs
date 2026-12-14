//! A palette choice is not the cycle shortcut: selecting the parent is inert.
//! Enter on a child sets exactly the selected mode, even in System mode.
use super::{PaletteLabel, PaletteTarget};
use crate::locale::tr;
use egui::{Context, Event, Id, Key, Modifiers, TextEdit, Ui};

pub(super) struct Page {
    pub(super) parent: String,
    field: Id,
}

pub(super) fn matches(query: &str) -> bool {
    [
        "change appearance",
        "화면 모드 변경",
        "cycle appearance",
        "light",
        "dark",
        "system",
        "toggle",
        "mode",
        "라이트",
        "다크",
        "시스템",
    ]
    .iter()
    .any(|alias| alias.contains(query))
}

pub(super) fn options(query: &str, current: &str) -> Vec<(PaletteTarget, PaletteLabel<'static>)> {
    let key = query.trim().to_lowercase();
    [
        ("system", "System", "시스템"),
        ("light", "Light", "라이트"),
        ("dark", "Dark", "다크"),
    ]
    .into_iter()
    .filter(|&(mode, _, ko)| {
        [mode, ko, "appearance", "mode", "모양"]
            .into_iter()
            .any(|s| s.contains(&key))
    })
    .map(|(mode, en, ko)| {
        let label = tr(en, ko);
        let title = if mode == current {
            format!("{label}     {}", tr("Current", "현재"))
        } else {
            label.to_owned()
        };
        (PaletteTarget::Appearance(mode), PaletteLabel::Line(title))
    })
    .collect()
}

impl Page {
    pub(super) fn new(ctx: &Context, parent: String) -> Self {
        let field = Id::new(("palette-appearance-input", ctx.viewport_id()));
        // Keep child and command histories separate even after an external close.
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field));
        Self { parent, field }
    }

    pub(super) fn clear(&self, ctx: &Context) {
        ctx.memory_mut(|m| m.surrender_focus(self.field));
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(self.field));
    }

    pub(super) fn input(
        &self,
        ui: &mut Ui,
        query: &mut String,
        click: bool,
        back: &mut bool,
    ) -> egui::Response {
        // Only a fresh, unmodified Backspace on the empty child input returns.
        // A deletion of its last character is still a normal text edit.
        *back = query.is_empty()
            && ui.memory(|m|m.has_focus(self.field))
            && ui.input(|i| i.focused && !i.pointer.any_down() && i.raw.dropped_files.is_empty()
                && { let mut events = i.events.iter().filter(|e| !matches!(e, Event::PointerMoved(_) | Event::MouseMoved(_) | Event::Key {pressed:false,..}));
                matches!(events.next(), Some(Event::Key {key:Key::Backspace, pressed:true, repeat:false, modifiers, ..}) if *modifiers==Modifiers::NONE) && events.next().is_none()});
        ui.horizontal(|ui| {
            let previous = ui.button(tr("Back", "뒤로"));
            if click && previous.clicked() {
                *back = true;
            }
            ui.add(
                TextEdit::singleline(query)
                    // Enter belongs to the palette (including held/repeated
                    // Enter from the parent), not to TextEdit's blur logic.
                    .return_key(None)
                    .id(self.field)
                    .desired_width(f32::INFINITY)
                    .hint_text(tr("Change appearance", "화면 모드 변경")),
            )
        })
        .inner
    }
}
