//! Scope-specific callers must reset the press whenever the target changes.
// Keep egui's button ID stable across language changes. A release followed
// by a new press in the same input batch cannot authorize the old release.
pub(crate) fn clicked(response: egui::Response, pressed: &mut Option<egui::Id>) -> bool {
    if !response.enabled() {
        response.surrender_focus();
        return false;
    }
    let held = *pressed == Some(response.id);
    if (response.is_pointer_button_down_on() || response.contains_pointer())
        && response
            .ctx
            .input(|i| i.pointer.primary_pressed() && i.pointer.primary_down())
    {
        *pressed = Some(response.id);
    }
    if response.clicked_by(egui::PointerButton::Primary) {
        return held
            || response.ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed,
                        ..
                    } => Some(*pressed),
                    _ => None,
                }) == Some(true)
            });
    }
    response.clicked()
        && !response.ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Enter | egui::Key::Space,
                        pressed: true,
                        repeat: true,
                        ..
                    }
                )
            })
        })
}
