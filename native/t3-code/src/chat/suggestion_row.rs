//! An offer may be replaced between pressing a button and releasing it.
//! Retain only an opaque identity and the uninterrupted presentation span.
use super::{Decision, Icon, accent, button, chip, muted, take_suggestion};
use egui::{Event, Id, InputState, Key, PointerButton, Response, RichText, Ui};

#[derive(Clone, Copy)]
struct Visit {
    owner: Id,
    first: u64,
    last: u64,
    pressed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Shortcut,
    Key,
    Pointer,
}

// A pointer release may not outrun the editor's pending text, IME or Enter.
// Observe raw input without taking any of the editor's events.
fn action(input: &InputState, held: &mut bool) -> Option<Action> {
    let prior = std::mem::take(held);
    if !input.focused || !input.modifiers.is_none() {
        return None;
    }
    let (mut down, mut up, mut key, mut space) = (false, false, None, false);
    for event in &input.raw.events {
        match event {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed,
                modifiers,
                ..
            } if modifiers.is_none() && !up => {
                if *pressed {
                    if down || prior {
                        return None;
                    }
                    down = true;
                } else {
                    up = true;
                }
            }
            Event::Key {
                key: k,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.is_none() && key.is_none() => key = Some(*k),
            Event::Text(s) if !space && s == " " => space = true,
            Event::PointerMoved(_) | Event::MouseMoved(_) | Event::Key { pressed: false, .. } => {}
            _ => return None,
        }
    }
    if prior || down {
        if key.is_some() || space {
            return None;
        }
        *held = !up && input.pointer.primary_down();
        return (up && !input.pointer.any_down()).then_some(Action::Pointer);
    }
    if up || input.pointer.any_down() || (space && key != Some(Key::Space)) {
        return None;
    }
    match key? {
        Key::Tab | Key::ArrowRight | Key::Escape => Some(Action::Shortcut),
        Key::Enter | Key::Space => Some(Action::Key),
        _ => None,
    }
}

fn sample(ui: &Ui, owner: Id, composing: bool) -> (Id, Option<Action>) {
    let pass = ui.ctx().cumulative_pass_nr();
    let slot = ui.make_persistent_id(("prompt-offer", ui.ctx().viewport_id()));
    let active = ui.is_enabled() && ui.memory(|m| m.allows_interaction(ui.layer_id()));
    let mut visit = ui
        .data(|d| d.get_temp::<Visit>(slot))
        .filter(|v| active && v.owner == owner && v.last.checked_add(1) == Some(pass))
        .unwrap_or(Visit {
            owner,
            first: pass,
            last: pass,
            pressed: false,
        });
    visit.last = pass;
    // A shortcut in the very frame the offer changes still refers to the old row.
    let gesture = if active && !composing && visit.first != pass {
        ui.input(|input| action(input, &mut visit.pressed))
    } else {
        visit.pressed = false;
        None
    };
    ui.data_mut(|d| {
        if active {
            d.insert_temp(slot, visit)
        } else {
            d.remove::<Visit>(slot)
        }
    });
    (owner.with(visit.first), gesture)
}

fn controls(ui: &mut Ui, salt: Id, text: &str) -> [Response; 2] {
    ui.push_id(salt, |ui| {
        ui.horizontal_wrapped(|ui| {
            let accept = ui
                .selectable_label(false, RichText::new(text).color(accent()))
                .on_hover_text(crate::locale::tr(
                    "Tab or → to accept",
                    "Tab 또는 →로 입력하기",
                ));
            chip(ui, "Tab · →", muted());
            let close = button(ui, Icon::Close, "", false).on_hover_text(crate::locale::tr(
                "Dismiss suggestion · Esc",
                "이 추천 닫기 · Esc",
            ));
            [accept, close]
        })
        .inner
    })
    .inner
}

pub(super) fn show(
    ui: &mut Ui,
    editor: Id,
    owner: Id,
    text: &str,
    composing: bool,
) -> Option<Decision> {
    let (salt, gesture) = sample(ui, owner, composing);
    let shortcut = if gesture == Some(Action::Shortcut) {
        take_suggestion(ui.ctx(), editor)
    } else {
        None
    };
    let [accept, close] = controls(ui, salt, text);
    let activated = |r: &Response| match gesture {
        Some(Action::Pointer) => {
            r.clicked_by(PointerButton::Primary)
                && r.interact_pointer_pos()
                    .is_some_and(|pos| r.interact_rect.contains(pos))
        }
        Some(Action::Key) => r.clicked() && r.has_focus() && !r.gained_focus(),
        _ => false,
    };
    if activated(&accept) {
        Some(Decision::Accept)
    } else if activated(&close) {
        Some(Decision::Dismiss)
    } else {
        shortcut
    }
}

#[cfg(test)]
mod tests;
