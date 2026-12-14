//! Match pointer presses to the same reply and target at release. Keyboard
//! and accessibility clicks still belong entirely to egui.
use egui::{Event, Id, PointerButton, Response};
use std::{collections::hash_map::RandomState, hash::BuildHasher};

#[derive(Clone)]
struct Press {
    pass: u64,
    key: RandomState,
    value: u64,
}

pub(super) fn selected(link: &Response, reply: Option<(Id, &str)>, url: &str) -> bool {
    let click = link.clicked();
    let Some((owner, text)) = reply else {
        return click;
    };
    accept(link, owner, text, url, false, click)
}

// Mirror egui 0.33.3 Hyperlink::ui. It opens before returning, so the
// check has to sit between the underlying Link and its OpenUrl command.
pub(super) fn hyperlink(
    ui: &mut egui::Ui,
    label: egui::RichText,
    url: String,
    reply: Option<(Id, &str)>,
) -> Response {
    let Some((owner, text)) = reply else {
        return ui.hyperlink_to(label, url);
    };
    let link = ui.link(label);
    let new_tab = link.clicked_with_open_in_background();
    let click = new_tab || link.clicked();
    if accept(&link, owner, text, &url, true, click) {
        ui.ctx().open_url(egui::OpenUrl {
            url: url.clone(),
            new_tab,
        });
    }
    if ui.style().url_in_tooltip {
        link.on_hover_text(url)
    } else {
        link
    }
}

// Never infer a click. A union of wrapped link rows need not own the actual
// keyboard focus: only guard captures and clicks from pointer buttons.
fn accept(link: &Response, owner: Id, text: &str, url: &str, web: bool, click: bool) -> bool {
    let held = link.is_pointer_button_down_on();
    let primary = link.clicked_by(PointerButton::Primary);
    let middle = web && link.middle_clicked();
    if !primary && !middle && (!held || click) {
        return click;
    }
    // A single transient witness per viewport. No text, path or stable hash
    // goes in a widget ID. A skipped pass also breaks continuity.
    let ctx = &link.ctx;
    let slot = Id::new(("reply-link-press", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    let prior = ctx.data_mut(|d| {
        let prior = d.get_temp::<Press>(slot);
        d.remove::<Press>(slot);
        prior.filter(|p| p.pass.checked_add(1) == Some(pass))
    });
    if !link.enabled() || !link.contains_pointer() || !link.interact_rect.is_positive() {
        return false;
    }
    let Some((down, mid)) = ctx.input(|i| {
        let p = &i.pointer;
        let left = primary || p.button_down(PointerButton::Primary);
        let mid = middle || p.button_down(PointerButton::Middle);
        if left == mid || mid && !web || !i.focused || p.is_decidedly_dragging() {
            return None;
        }
        let button = if mid {
            PointerButton::Middle
        } else {
            PointerButton::Primary
        };
        // Accept a single down/up pair in one pass, never a release followed
        // by another press: the release could belong to the previous target.
        let (mut down, mut up) = (false, false);
        for event in &i.raw.events {
            match event {
                Event::PointerButton {
                    button: b,
                    pressed: true,
                    ..
                } if *b == button && !down && !up => down = true,
                Event::PointerButton {
                    button: b,
                    pressed: false,
                    ..
                } if *b == button && !up => up = true,
                Event::PointerButton { .. }
                | Event::PointerGone
                | Event::WindowFocused(false)
                | Event::MouseWheel { .. }
                | Event::Key { pressed: true, .. }
                | Event::Ime(_)
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Copy
                | Event::Cut => return None,
                _ => {}
            }
        }
        Some((down && p.button_pressed(button), mid))
    }) else {
        return false;
    };
    if down && !held {
        return click;
    }
    let (key, expected) = if down {
        (RandomState::new(), None)
    } else if let Some(old) = prior {
        (old.key, Some(old.value))
    } else {
        return false;
    };
    let value = key.hash_one((owner, link.layer_id, link.id, text, url, web, mid));
    if expected.is_some_and(|previous| previous != value) {
        return false;
    }
    if held {
        ctx.data_mut(|d| d.insert_temp(slot, Press { pass, key, value }));
    }
    click && !held
}

#[cfg(test)]
mod tests;
