//! Native editor key handling, run before the command palette or TextEdit handles keys.
use super::Commands;
use crate::settings::SendShortcut;
use egui::{Context, Event, Id, ImeEvent, Key, Modifiers};

pub(crate) fn composer_id(thread: &str) -> Id {
    Id::new(("t3-composer", thread))
}

impl Commands {
    /// egui-winit can report the candidate-confirming Enter before *or* after Commit.
    /// Keep the entire confirmation frame for the IME, without suppressing the user's
    /// next independent Enter. Enabled alone is not a composition on macOS.
    pub(super) fn begin_keyboard_frame(&mut self, ctx: &Context, thread: &str) -> bool {
        // egui computes Tab/Escape focus changes before the app sees this frame.
        // An Escape used to cancel composition must not also blur the editor.
        let mut focused = ctx.memory(|m| m.focused());
        if focused.is_none()
            && let Some(id) = self.ime_owner
            && ctx.memory(|m| m.had_focus_last_frame(id))
            && ctx.input(|i| i.focused && i.key_pressed(Key::Escape))
        {
            ctx.memory_mut(|m| m.request_focus(id));
            focused = Some(id);
        }
        let reserved = ctx.input_mut(|i| {
            self.composer_focus = i.focused && focused == Some(composer_id(thread));
            if !i.focused || focused != self.ime_owner {
                self.ime_owner = None;
            }
            let mut reserved = self.ime_owner.is_some();
            for event in &i.events {
                match event {
                    Event::Ime(ImeEvent::Preedit(text)) => {
                        self.ime_owner = focused.filter(|_| i.focused && !text.is_empty());
                        reserved |= !text.is_empty();
                    }
                    Event::Ime(ImeEvent::Commit(_)) => {
                        self.ime_owner = None;
                        reserved = true;
                    }
                    Event::Ime(ImeEvent::Disabled) => self.ime_owner = None,
                    _ => {}
                }
            }
            if reserved {
                // TextEdit and the terminal must still see preedit, commit and key releases.
                i.events
                    .retain(|e| !matches!(e, Event::Key { pressed: true, .. }));
            }
            reserved
        });
        if reserved {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        reserved
    }
}

// InputState::consume_key intentionally ignores extra Shift/Alt and accepts repeats.
// Neither is suitable for the chat editor: Shift/Alt+Enter are line breaks.
fn take_press(ctx: &Context, id: Id, key: Key, accepts: impl Fn(Modifiers) -> bool) -> bool {
    if !ctx.memory(|m| m.has_focus(id)) {
        return false;
    }
    let (pressed, consumed) = ctx.input_mut(|i| {
        let mut pressed = false;
        let before = i.events.len();
        if i.focused {
            i.events.retain(|e| {
                if let Event::Key {
                    key: k,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } = e
                    && *k == key
                    && accepts(*modifiers)
                {
                    pressed |= !*repeat;
                    return false;
                }
                true
            });
        }
        (pressed, i.events.len() != before)
    });
    if consumed && key == Key::Tab {
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    }
    pressed
}

pub(crate) fn take_send(ctx: &Context, id: Id, mode: SendShortcut, draft: &str) -> bool {
    let requires_modifier = mode.requires_modifier(draft);
    take_press(ctx, id, Key::Enter, |m| {
        !m.shift && !m.alt && (!requires_modifier || m.command || m.mac_cmd || m.ctrl)
    })
}

pub(crate) fn take_suggestion(ctx: &Context, id: Id) -> bool {
    take_press(ctx, id, Key::Tab, |m| m == Modifiers::NONE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CentralPanel, RawInput, TextEdit};

    fn key(key: Key, modifiers: Modifiers, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[derive(Default)]
    struct Editor {
        ctx: Context,
        commands: Commands,
        text: String,
    }

    impl Editor {
        // Exercise real egui focus, repeat tagging, IME replacement and newline insertion.
        fn frame(&mut self, events: Vec<Event>, mode: SendShortcut) -> (bool, bool) {
            let mut actions = (false, false);
            let id = composer_id("thread");
            let _ = self.ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    self.commands.begin_keyboard_frame(ctx, "thread");
                    CentralPanel::default().show(ctx, |ui| {
                        actions.0 |= take_send(ctx, id, mode, &self.text);
                        actions.1 |= take_suggestion(ctx, id);
                        let field = ui.add(TextEdit::multiline(&mut self.text).id(id));
                        if ctx.cumulative_frame_nr() == 0 {
                            field.request_focus();
                        }
                        let _ = ui.button("Other focus target");
                    });
                },
            );
            actions
        }
    }

    #[test]
    fn ime_confirmation_does_not_dispatch_or_corrupt_a_korean_syllable() {
        use SendShortcut::Enter;
        for key_first in [false, true] {
            let mut editor = Editor::default();
            editor.frame(vec![], Enter);
            editor.frame(
                vec![
                    Event::Ime(ImeEvent::Enabled),
                    Event::Ime(ImeEvent::Preedit("ㅎ".into())),
                ],
                Enter,
            );
            assert_eq!(editor.text, "ㅎ");
            editor.frame(vec![Event::Ime(ImeEvent::Preedit("한".into()))], Enter);
            assert_eq!(editor.text, "한");
            assert_eq!(
                editor.frame(vec![key(Key::Tab, Modifiers::NONE, true)], Enter),
                (false, false)
            );
            let mut events = vec![
                key(Key::Tab, Modifiers::NONE, false),
                Event::Ime(ImeEvent::Commit("한".into())),
                Event::Ime(ImeEvent::Disabled),
            ];
            events.insert(
                if key_first { 1 } else { 3 },
                key(Key::Enter, Modifiers::NONE, true),
            );
            assert!(editor.ctx.memory(|m| m.has_focus(composer_id("thread"))));
            assert_eq!(editor.frame(events, Enter), (false, false));
            assert_eq!(editor.text, "한");
            let confirm = vec![
                key(Key::Enter, Modifiers::NONE, false),
                key(Key::Enter, Modifiers::NONE, true),
            ];
            assert_eq!(editor.frame(confirm, Enter), (true, false));
            assert_eq!(
                editor.frame(vec![key(Key::Enter, Modifiers::NONE, true)], Enter),
                (false, false)
            );
            assert_eq!(editor.text, "한");
        }
    }

    #[test]
    fn multiline_send_is_dynamic_and_newline_modifiers_survive_text_edit() {
        use SendShortcut::*;
        let mut editor = Editor::default();
        editor.frame(vec![], Multiline);
        let press = |mods| vec![key(Key::Enter, mods, true), key(Key::Enter, mods, false)];
        assert!(editor.frame(press(Modifiers::NONE), Multiline).0);
        for modifier in [Modifiers::SHIFT, Modifiers::ALT] {
            assert!(!editor.frame(press(modifier), Enter).0);
        }
        assert_eq!(editor.text, "\n\n");
        assert!(!editor.frame(press(Modifiers::NONE), Multiline).0);
        assert_eq!(editor.text, "\n\n\n");
        for modifier in [Modifiers::CTRL, Modifiers::MAC_CMD] {
            assert!(editor.frame(press(modifier), Multiline).0);
        }
        assert_eq!(editor.text, "\n\n\n");
        let mut editor = Editor::default();
        editor.frame(vec![], Modified);
        assert!(!editor.frame(press(Modifiers::NONE), Modified).0);
        assert_eq!(editor.text, "\n");
        assert!(editor.frame(press(Modifiers::COMMAND), Modified).0);
    }

    #[test]
    fn escaping_ime_cancels_preedit_but_does_not_dismiss_the_editor() {
        let mut editor = Editor::default();
        let mode = SendShortcut::Enter;
        editor.frame(vec![], mode);
        editor.frame(
            vec![
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("ㅂ".into())),
            ],
            mode,
        );
        editor.frame(
            vec![
                key(Key::Escape, Modifiers::NONE, true),
                Event::Ime(ImeEvent::Preedit(String::new())),
                Event::Ime(ImeEvent::Disabled),
            ],
            mode,
        );
        assert_eq!(editor.text, "");
        assert!(editor.ctx.memory(|m| m.has_focus(composer_id("thread"))));
        assert!(
            editor
                .frame(
                    vec![
                        Event::Ime(ImeEvent::Enabled),
                        key(Key::Enter, Modifiers::NONE, true)
                    ],
                    mode
                )
                .0
        );
    }

    #[test]
    fn editor_ignores_foreign_focus_and_accepts_only_unmodified_tab() {
        let mut editor = Editor::default();
        let mode = SendShortcut::Enter;
        assert_eq!(
            editor.frame(vec![key(Key::Enter, Modifiers::COMMAND, true)], mode),
            (false, false)
        );
        assert_eq!(
            editor.frame(vec![key(Key::Tab, Modifiers::SHIFT, true)], mode),
            (false, false)
        );
        let mut editor = Editor::default();
        editor.frame(vec![], mode);
        assert_eq!(
            editor.frame(vec![key(Key::Tab, Modifiers::NONE, true)], mode),
            (false, true)
        );
        assert!(editor.ctx.memory(|m| m.has_focus(composer_id("thread"))));
    }
}
