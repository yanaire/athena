//! Native editor key handling, run before the command palette or TextEdit handles keys.
use super::Commands;
use crate::{settings::SendShortcut, suggestion::Decision};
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
    if consumed && matches!(key, Key::Tab | Key::ArrowRight) {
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

pub(crate) fn insert_suggestion(ctx: &Context, id: Id, draft: &mut String, text: String) {
    if !draft.is_empty() {
        return;
    }
    *draft = text;
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = egui::text::CCursor::new(draft.chars().count());
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(end)));
    egui::TextEdit::store_state(ctx, id, state);
}

pub(crate) fn take_suggestion(ctx: &Context, id: Id) -> Option<Decision> {
    // TextEdit has not applied this frame's paste/typing yet. Never prepend
    // a prediction to it or let an Enter from the same frame submit it.
    if ctx.input(|i| {
        !i.focused
            || i.events.iter().any(|event| match event {
                Event::Text(s) | Event::Paste(s) => !s.is_empty(),
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    ..
                } => true,
                _ => false,
            })
    }) {
        return None;
    }
    // egui clears focus at the start of an Escape frame. Recover only the
    // composer that had it, and only when no other editor took focus.
    if ctx.memory(|m| m.focused().is_none() && m.had_focus_last_frame(id))
        && ctx.input(|i| {
            i.events.iter().any(|event| match event {
                Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => *modifiers == Modifiers::NONE,
                _ => false,
            })
        })
    {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    let plain = |m| m == Modifiers::NONE;
    if take_press(ctx, id, Key::Escape, plain) {
        Some(Decision::Dismiss)
    } else if take_press(ctx, id, Key::Tab, plain) || take_press(ctx, id, Key::ArrowRight, plain) {
        Some(Decision::Accept)
    } else {
        None
    }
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
        dismissed: bool,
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
                        if self.text.is_empty() && !self.dismissed {
                            match take_suggestion(ctx, id) {
                                Some(Decision::Accept) => {
                                    actions.1 = true;
                                    insert_suggestion(ctx, id, &mut self.text, "추천 🙂".into());
                                }
                                Some(Decision::Dismiss) => self.dismissed = true,
                                None => {}
                            }
                        }
                        actions.0 |= take_send(ctx, id, mode, &self.text);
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
    fn suggestion_keys_keep_focus_without_submitting_or_reacting_to_repeats() {
        let mode = SendShortcut::Enter;
        for action in [Key::Tab, Key::ArrowRight, Key::Escape] {
            let mut editor = Editor::default();
            let press = || vec![key(action, Modifiers::NONE, true)];
            editor.frame(vec![], mode);
            assert_eq!(editor.frame(press(), mode), (false, action != Key::Escape));
            assert_eq!(editor.dismissed, action == Key::Escape);
            assert!(editor.ctx.memory(|m| m.has_focus(composer_id("thread"))));
            if action != Key::Escape {
                assert_eq!(editor.text, "추천 🙂");
                editor.text.clear();
            }
            assert_eq!(editor.frame(press(), mode), (false, false));
            assert!(editor.text.is_empty());
        }
    }

    #[test]
    fn accepted_text_stays_editable_at_end_and_clearing_reoffers_it() {
        let mut editor = Editor::default();
        let mode = SendShortcut::Enter;
        let press = |k, modifiers| vec![key(k, modifiers, true), key(k, modifiers, false)];
        editor.frame(vec![], mode);
        assert_eq!(
            editor.frame(press(Key::ArrowRight, Modifiers::NONE), mode),
            (false, true)
        );
        assert_eq!(
            editor.frame(vec![Event::Text("!".into())], mode),
            (false, false)
        );
        assert_eq!(editor.text, "추천 🙂!");
        editor.frame(press(Key::A, Modifiers::COMMAND), mode);
        editor.frame(press(Key::Backspace, Modifiers::NONE), mode);
        assert!(editor.text.is_empty());
        assert_eq!(
            editor.frame(press(Key::Tab, Modifiers::NONE), mode),
            (false, true)
        );
        assert_eq!(editor.text, "추천 🙂");
    }

    #[test]
    fn suggestions_never_override_focus_modifiers_ime_or_pending_typing() {
        let mode = SendShortcut::Enter;
        let mut unfocused = Editor::default();
        assert_eq!(
            unfocused.frame(vec![key(Key::Enter, Modifiers::COMMAND, true)], mode),
            (false, false)
        );
        for action in [Key::Tab, Key::ArrowRight, Key::Escape] {
            let press = || key(action, Modifiers::NONE, true);
            let mut unfocused = Editor::default();
            assert_eq!(unfocused.frame(vec![press()], mode), (false, false));
            assert!(!unfocused.dismissed);
            for modifier in [
                Modifiers::SHIFT,
                Modifiers::CTRL,
                Modifiers::ALT,
                Modifiers::MAC_CMD,
            ] {
                let mut editor = Editor::default();
                editor.frame(vec![], mode);
                assert_eq!(
                    editor.frame(vec![key(action, modifier, true)], mode),
                    (false, false)
                );
                assert!(!editor.dismissed);
            }
            for edit in [
                Event::Paste("입력".into()),
                Event::Text("입력".into()),
                Event::Ime(ImeEvent::Commit("입력".into())),
            ] {
                let mut editor = Editor::default();
                editor.frame(vec![], mode);
                assert_eq!(editor.frame(vec![edit, press()], mode), (false, false));
                assert!(!editor.dismissed);
            }
            let mut editor = Editor {
                text: "직접 입력".into(),
                ..Default::default()
            };
            editor.frame(vec![], mode);
            assert_eq!(editor.frame(vec![press()], mode), (false, false));
            assert_eq!(editor.text, "직접 입력");
            assert!(!editor.dismissed);
        }
    }
}
