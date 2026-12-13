//! No backend: exercise the real egui focus, keyboard and popup paths.
use super::{composer_id, dialog_cover, take_send};
use crate::{app::Draft, commands::Commands, settings::SendShortcut};
use egui::{
    Context, Event, Id, ImeEvent, Key, Modifiers, PointerButton, Pos2, RawInput, TextEdit, Ui,
};

struct Scene {
    ctx: Context,
    keys: Commands,
    draft: Draft,
    settings: bool,
    filter: String,
    focus: bool,
    sends: usize,
    menu: Pos2,
    visible_menu: bool,
    actions: usize,
}

impl Scene {
    fn new() -> Self {
        let mut s = Self {
            ctx: Context::default(),
            keys: Commands::default(),
            draft: Draft {
                text: "unsent".into(),
                attachments: vec![serde_json::json!({"name":"demo.txt"})],
            },
            settings: false,
            filter: String::new(),
            focus: true,
            sends: 0,
            menu: Pos2::ZERO,
            visible_menu: false,
            actions: 0,
        };
        s.frame(vec![]);
        s.frame(vec![]);
        s
    }

    fn frame(&mut self, events: Vec<Event>) {
        let ctx = self.ctx.clone();
        let editor = composer_id("active");
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                self.keys.begin_keyboard_frame(ctx, "active");
                self.visible_menu = false;
                egui::CentralPanel::default().show(ctx, |ui| {
                    if self.settings {
                        let guard = dialog_cover(ui, editor, &mut self.focus);
                        ui.scope_builder(guard, |ui| self.draw(ui, editor));
                    } else {
                        self.draw(ui, editor);
                    }
                });
                if self.settings {
                    egui::Window::new("Settings").show(ctx, |ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.filter)
                                .id(Id::new("filter"))
                                .return_key(None),
                        );
                    });
                }
            },
        );
    }

    fn draw(&mut self, ui: &mut Ui, editor: Id) {
        // Probe without the extra command guard: the old owner must already
        // be gone before take_send or a widget can process the next event.
        self.sends += usize::from(take_send(
            ui.ctx(),
            editor,
            SendShortcut::Enter,
            &self.draft.text,
        ));
        let response = ui.add(TextEdit::multiline(&mut self.draft.text).id(editor));
        if self.focus && response.enabled() {
            response.request_focus();
            self.focus = false;
        }
        let r = ui.menu_button("Options", |ui| {
            self.visible_menu = true;
            let item = ui.button("Action");
            if item.clicked() {
                self.actions += 1;
            }
            if !ui.is_sizing_pass() {
                item.request_focus();
            }
        });
        self.menu = r.response.rect.center();
    }
}

fn key(pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key: Key::Enter,
        pressed,
        physical_key: None,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn settings_leave_draft_and_attachment_intact_and_do_not_replay_enter() {
    let mut s = Scene::new();
    let draft = s.draft.clone();
    let editor = composer_id("active");
    assert!(s.ctx.memory(|m| m.has_focus(editor)));
    s.settings = true;
    s.frame(vec![Event::Paste("not chat".into()), key(true, false)]);
    assert!(!s.ctx.memory(|m| m.has_focus(editor)));
    assert!(s.focus);
    s.frame(vec![Event::Text("not chat".into()), key(true, true)]);
    s.settings = false;
    s.frame(vec![key(true, true)]);
    s.frame(vec![key(false, false)]);
    assert!(s.ctx.memory(|m| m.has_focus(editor)));
    assert!(s.draft == draft);
    assert_eq!(s.sends, 0);
    s.frame(vec![key(true, false)]);
    assert_eq!(s.sends, 1);
}

#[test]
fn filter_keeps_focus_and_ime_even_with_a_pending_composer_focus_request() {
    let mut s = Scene::new();
    let draft = s.draft.clone();
    s.settings = true;
    s.frame(vec![]);
    s.frame(vec![]);
    let field = Id::new("filter");
    s.ctx.memory_mut(|m| m.request_focus(field));
    s.frame(vec![]);
    s.focus = true;
    s.frame(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("모".into())),
    ]);
    s.frame(vec![
        Event::Ime(ImeEvent::Commit("모양".into())),
        key(true, false),
    ]);
    assert_eq!(s.filter, "모양");
    assert!(s.ctx.memory(|m| m.has_focus(field)));
    assert!(s.draft == draft);
    assert_eq!(s.sends, 0);
}

#[test]
fn old_overflow_does_not_stay_interactive_behind_settings() {
    let mut s = Scene::new();
    for pressed in [true, false] {
        s.frame(vec![
            Event::PointerMoved(s.menu),
            Event::PointerButton {
                pos: s.menu,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    s.frame(vec![]);
    s.frame(vec![]);
    assert!(s.visible_menu);
    s.settings = true;
    s.frame(vec![key(true, false)]);
    assert!(!s.visible_menu);
    s.frame(vec![key(false, false)]);
    s.settings = false;
    s.frame(vec![]);
    assert!(!s.visible_menu);
    assert_eq!((s.sends, s.actions), (0, 0));
}

#[test]
fn dialog_first_frame_keeps_input_off_the_previous_editor() {
    for e in [
        key(true, false),
        Event::Text("이전".into()),
        Event::Paste("다음".into()),
        Event::Ime(ImeEvent::Commit("입력".into())),
    ] {
        let mut s = Scene::new();
        let draft = s.draft.clone();
        s.settings = true;
        s.frame(vec![e]);
        assert!(s.draft == draft);
        assert_eq!(s.sends, 0);
        s.settings = false;
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(s.draft == draft);
        assert_eq!(s.sends, 0);
    }
}
