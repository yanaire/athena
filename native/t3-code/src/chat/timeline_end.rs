//! An overlay, not a timeline row: showing it never changes content height.
use crate::{
    locale::tr,
    theme::{border, hover_fill, ink, surface},
};
use egui::{
    Event, Id, Key, PointerButton, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType,
    scroll_area::{ScrollAreaOutput, State},
    vec2,
};

#[derive(Clone, Copy)]
struct Away {
    visit: Id,
    pass: u64,
    since: f64,
}

/// Scroll-to-row and bottom-follow are mutually exclusive for this pass.
/// Afterward egui keeps the requested position until the reader returns.
pub(super) fn messages(thread: &str, reveal: bool) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(("chat", thread))
        .stick_to_bottom(!reveal)
        .animated(!reveal)
        .auto_shrink([false, false])
}

// Matches the original 40 px re-arm distance and 150 ms show-only debounce.
// The timer and pointer target must not carry across A -> B -> A.
pub(super) fn show(
    ui: &mut Ui,
    scroll: &ScrollAreaOutput<()>,
    owner: Id,
    composer: Id,
    blocked: bool,
) {
    let viewport = scroll.inner_rect.intersect(ui.clip_rect());
    let end = scroll.content_size.y - scroll.inner_rect.height();
    if blocked
        || !ui.is_enabled()
        || viewport.width() < 36.
        || viewport.height() < 48.
        || end - scroll.state.offset.y <= 40.
        || egui::Popup::is_any_open(ui.ctx())
        || ui.memory(|m| m.top_modal_layer().is_some())
    {
        return;
    }
    // A wheel or competing gesture during a held click retires that target:
    // a later release at the same coordinates must not snap the reader back.
    if ui.input(|i| !i.focused || (i.pointer.any_down() && !single_gesture(i))) {
        return;
    }
    let visit = scroll.id.with(owner);
    let slot = ui.id().with("timeline-away");
    let pass = ui.ctx().cumulative_pass_nr();
    let now = ui.input(|i| i.time);
    let since = ui.data_mut(|d| {
        let last = d.get_temp::<Away>(slot);
        let since = last
            .filter(|v| v.visit == visit && v.pass.checked_add(1) == Some(pass))
            .map_or(now, |v| v.since);
        d.insert_temp(slot, Away { visit, pass, since });
        since
    });
    let wait = 0.15 - (now - since);
    if wait > 0. {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(wait));
        return;
    }
    let id = visit.with(("scroll-to-end", since.to_bits()));
    let label = tr("Scroll to end", "맨 아래로");
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), egui::FontId::proportional(12.), ink());
    let full = text.size().x + 40.;
    let narrow = full + 8. > viewport.width();
    let rect = Rect::from_center_size(
        viewport.center_bottom() - vec2(0., 17.),
        vec2(if narrow { 28. } else { full }, 26.),
    );
    let button = ui
        .interact(rect, id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, button.enabled(), label));
    let button = if narrow {
        button.on_hover_text(label)
    } else {
        button
    };
    let hot = button.hovered() || button.has_focus();
    let p = ui.painter();
    p.rect(
        rect,
        13.,
        if hot { hover_fill() } else { surface() },
        Stroke::new(1_f32, if button.has_focus() { ink() } else { border() }),
        egui::StrokeKind::Inside,
    );
    let arrow = rect.left_center() + vec2(14., 0.);
    p.add(egui::Shape::line(
        vec![
            arrow - vec2(4., 2.),
            arrow + vec2(0., 2.),
            arrow + vec2(4., -2.),
        ],
        Stroke::new(1.5_f32, ink()),
    ));
    if !narrow {
        p.galley(
            rect.left_center() + vec2(26., -text.size().y / 2.),
            text,
            ink(),
        );
    }

    if !button.clicked() || !ui.input(|i| !i.pointer.any_down() && single_gesture(i)) {
        return;
    }
    if button.clicked_by(PointerButton::Primary) {
        if !button
            .interact_pointer_pos()
            .is_some_and(|pos| rect.contains(pos))
        {
            return;
        }
        // Like the fork's onPointerDown preventDefault, keep an active editor.
        ui.memory_mut(|m| {
            if m.had_focus_last_frame(composer) && m.focused().is_none() {
                m.request_focus(composer);
            }
        });
    }
    // Only this explicit visit's click may re-arm stick_to_bottom. A fresh
    // egui state clears residual velocity and any previous scroll animation.
    // Seed the current end too, so another streamed row cannot land us short.
    let mut follow = State::default();
    follow.offset.y = end;
    follow.store(ui.ctx(), scroll.id);
    ui.ctx().request_repaint();
}

fn single_gesture(input: &egui::InputState) -> bool {
    let mut activations = 0;
    for event in &input.raw.events {
        match event {
            Event::Key {
                key: Key::Enter | Key::Space,
                pressed: true,
                repeat: false,
                ..
            }
            | Event::PointerButton {
                button: PointerButton::Primary,
                pressed: false,
                ..
            } => activations += 1,
            Event::Key { pressed: true, .. }
            | Event::MouseWheel { .. }
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::Ime(_)
            | Event::WindowFocused(false) => return false,
            _ => {}
        }
    }
    activations <= 1
}

#[cfg(test)]
mod tests;
