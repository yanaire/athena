//! An egui button also reports clicks for modified, repeated or IME Enter.
//! Inspect the batch without consuming events or retaining any text.
use egui::{Event, ImeEvent, InputState, Key, PointerButton, Response};

#[derive(Default)]
pub(super) struct Guard {
    composing: bool,
    pressed: bool,
}

pub(super) enum Gesture {
    None,
    Key,
    Pointer,
}

impl Guard {
    pub(super) fn observe(&mut self, input: &InputState) -> Gesture {
        let prior = std::mem::take(&mut self.pressed);
        let mut clean = input.focused && input.modifiers.is_none() && !self.composing;
        let (mut down, mut up, mut key, mut space) = (false, false, None, false);
        for event in &input.raw.events {
            match event {
                Event::Ime(event) => {
                    clean = false;
                    match event {
                        ImeEvent::Preedit(s) => self.composing = !s.is_empty(),
                        ImeEvent::Commit(_) | ImeEvent::Disabled => self.composing = false,
                        ImeEvent::Enabled => {}
                    }
                }
                Event::Key {
                    pressed: true,
                    key: k @ (Key::Enter | Key::Space),
                    modifiers,
                    repeat: false,
                    ..
                } => {
                    clean &= modifiers.is_none() && key.replace(*k).is_none();
                }
                Event::Text(text) => {
                    clean &= !space && text == " ";
                    space = true;
                }
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                    ..
                } => {
                    clean &= modifiers.is_none() && !up;
                    if *pressed {
                        clean &= !down && !prior;
                        down = true;
                    } else {
                        up = true;
                    }
                }
                Event::PointerMoved(_)
                | Event::MouseMoved(_)
                | Event::Key { pressed: false, .. } => {}
                _ => clean = false,
            }
        }
        if !input.focused {
            self.composing = false;
        }
        if clean {
            if let Some(key) = key {
                if (!space || key == Key::Space)
                    && !prior
                    && !down
                    && !up
                    && !input.pointer.any_down()
                {
                    return Gesture::Key;
                }
            } else if !space && (prior || down) {
                if up && !input.pointer.any_down() {
                    return Gesture::Pointer;
                }
                self.pressed = !up && input.pointer.primary_down();
            }
        }
        Gesture::None
    }
}

impl Gesture {
    pub(super) fn permits(&self, response: &Response) -> bool {
        match self {
            Self::Key => response.has_focus() && !response.gained_focus(),
            Self::Pointer => {
                response.clicked_by(PointerButton::Primary)
                    && response
                        .interact_pointer_pos()
                        .is_some_and(|pos| response.interact_rect.contains(pos))
            }
            Self::None => false,
        }
    }
}
