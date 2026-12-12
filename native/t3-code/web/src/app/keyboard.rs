//! Keyboard event boundaries shared by the browser UI. IME confirmation
//! belongs to the text field, not to shortcuts, even when Safari only marks 229.
use super::*;
use crate::shortcut::SendShortcut;

const STORAGE_KEY: &str = "t3-send-shortcut";

pub fn saved() -> SendShortcut {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(STORAGE_KEY).ok().flatten())
        .map(|raw| SendShortcut::parse(&raw))
        .unwrap_or_default()
}

pub fn save(mode: SendShortcut) {
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item(STORAGE_KEY, mode.key());
    }
}

pub fn reserved(event: &KeyboardEvent) -> bool {
    event.default_prevented()
        || event.is_composing()
        || event.key_code() == 229
        || event.key() == "Process"
}

// Query at the keystroke rather than subscribing an effect per composer.
// Chromium exposes keyboard geometry only in certain overlay configurations.
// A visual viewport height drop of 150px is T3's fallback; normalize zoom.
fn software_keyboard() -> bool {
    let win = window();
    let get = |value: &JsValue, name: &str| js_sys::Reflect::get(value, &name.into()).ok();
    if let Some(keyboard) = get(&win.navigator(), "virtualKeyboard")
        && let Some(rect) = get(&keyboard, "boundingRect")
        && let Some(height) = get(&rect, "height").and_then(|h| h.as_f64())
        && (height > 0.
            || get(&keyboard, "overlaysContent").and_then(|v| v.as_bool()) == Some(true))
    {
        return height > 0.;
    }
    win.visual_viewport().is_some_and(|viewport| {
        win.inner_height()
            .ok()
            .and_then(|h| h.as_f64())
            .is_some_and(|height| height - viewport.height().round() * viewport.scale() > 150.)
    })
}

pub fn send(event: &KeyboardEvent, needs_modifier: bool) -> bool {
    if event.key() != "Enter" || reserved(event) || event.shift_key() || event.alt_key() {
        return false;
    }
    if !event.meta_key()
        && !event.ctrl_key()
        && (needs_modifier || event.code().is_empty() || software_keyboard())
    {
        return false;
    }
    event.prevent_default();
    !event.repeat()
}
