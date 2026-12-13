//! Context menu input belongs to the viewport, not to the focused shell.
//! A split pane can paint before or after the pane that owns the menu.
use super::*;

const MENU_KEYS: [Key; 8] = [
    Key::Enter,
    Key::Space,
    Key::Tab,
    Key::Escape,
    Key::ArrowUp,
    Key::ArrowDown,
    Key::ArrowLeft,
    Key::ArrowRight,
];

#[derive(Default, Clone, Copy)]
struct Capture {
    popup: Option<egui::Id>,
    pass: Option<u64>,
    held: [bool; MENU_KEYS.len()],
}

pub(super) fn captures(response: &egui::Response, popup: egui::Id) -> bool {
    let ctx = &response.ctx;
    let key = egui::Id::new(("terminal-context-menu", ctx.viewport_id()));
    let mut c = ctx.data(|d| d.get_temp::<Capture>(key)).unwrap_or_default();
    let pass = ctx.cumulative_pass_nr();
    if response.secondary_clicked() {
        c.popup = Some(popup);
    }
    let active = response.secondary_clicked()
        || (response.hovered() && ctx.input(|i| i.pointer.secondary_down()))
        || c.pass == Some(pass)
        || c.popup.is_some_and(|id| egui::Popup::is_id_open(ctx, id));
    // The last repeat can share a frame with key-up. Don't mistake that for
    // an explicit new key press in the shell (or in a replacement tab).
    let repeat = ctx.input(|i| {
        let mut repeated = false;
        for (held, key) in c.held.iter_mut().zip(MENU_KEYS) {
            repeated |= *held
                && i.events.iter().any(|e| {
                    matches!(e,
                        Event::Key{key:k, pressed:true, repeat:true,..} if *k==key
                    )
                });
            *held = i.key_down(key) && (active || (*held && !i.key_released(key)));
        }
        repeated
    });
    let blocked = active || repeat;
    if blocked {
        c.pass = Some(pass);
    } else {
        c.popup = None;
    }
    ctx.data_mut(|d| d.insert_temp(key, c));
    blocked
}

pub(super) fn jump(ui: &mut Ui) -> bool {
    let r = ui.button(tr("Jump to latest", "최신 출력으로 이동"));
    r.clicked()
        && r.enabled()
        && ui.is_rect_visible(r.rect)
        && ui.input(|i| {
            let mut count = 0;
            for e in &i.events {
                match e {
                    Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    }
                    | Event::Key {
                        key: Key::Enter | Key::Space,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                        ..
                    } => count += 1,
                    Event::Key { pressed: true, .. }
                    | Event::PointerButton {
                        button: egui::PointerButton::Secondary,
                        ..
                    }
                    | Event::Paste(_)
                    | Event::Cut
                    | Event::Copy
                    | Event::Ime(_)
                    | Event::MouseWheel { .. }
                    | Event::WindowFocused(false) => return false,
                    Event::Text(s) if s != " " => return false,
                    _ => {}
                }
            }
            count <= 1
        })
}

#[cfg(test)]
mod tests;
