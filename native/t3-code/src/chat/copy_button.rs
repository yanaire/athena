//! The caller owns the message identity, eligibility, and source text.
//! Both timeline directions use the same icon and input checks.
use super::{hover_fill, ink, muted};
use egui::{Event, Id, Key, PointerButton, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};

pub(super) fn clicked(ui: &mut Ui, rect: Rect, id: Id, active: bool) -> bool {
    let hint = crate::locale::tr("Copy message", "메시지 복사");
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), hint));
    if !active || !ui.clip_rect().contains(rect.center()) {
        return false;
    }
    let r = r
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    let p = ui.painter();
    let hot = r.hovered() || r.has_focus();
    if hot {
        p.rect_filled(rect, 4., hover_fill());
    }
    let stroke = Stroke::new(1.25_f32, if hot { ink() } else { muted() });
    let front = Rect::from_center_size(rect.center() + vec2(1.5, 1.5), vec2(9., 9.));
    p.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Inside);
    let back = front.translate(vec2(-3., -3.));
    p.add(egui::Shape::line(
        vec![
            back.left_bottom() + vec2(1., 0.),
            back.left_bottom(),
            back.left_top(),
            back.right_top(),
            back.right_top() + vec2(0., 1.),
        ],
        stroke,
    ));
    if !r.clicked() && !r.is_pointer_button_down_on() {
        return false;
    }
    // egui treats modified Enter/Space as clicks too. Plain Space may also
    // arrive with its one printable space. Observe only; never consume text.
    let pointer = r.clicked_by(PointerButton::Primary);
    let (down, plain) = ui.input(|input| {
        let mut ok = input.modifiers.is_none();
        let mut typed = false;
        let mut space = false;
        for event in &input.raw.events {
            match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    space |= *key == Key::Space;
                    ok &= modifiers.is_none();
                }
                Event::PointerButton { modifiers, .. } => ok &= modifiers.is_none(),
                Event::Text(text) => {
                    ok &= !typed && text == " ";
                    typed = true;
                }
                _ => {}
            }
        }
        (
            input.pointer.button_pressed(PointerButton::Primary),
            ok && (!typed || (space && !pointer && !input.pointer.any_down())),
        )
    });
    // A modifier can be released before the mouse button. Retain no text.
    let blocked = id.with("copy-modified-press");
    if down || (!plain && r.is_pointer_button_down_on()) {
        ui.data_mut(|d| d.insert_temp(blocked, !plain));
    }
    plain
        && r.clicked()
        && (!pointer
            || (!ui.data(|d| d.get_temp::<bool>(blocked).unwrap_or_default())
                && r.interact_pointer_pos()
                    .is_some_and(|pos| r.interact_rect.contains(pos))))
}

// egui can attribute two clicks from one input batch to just the last
// widget. Do not interpret a mixed gesture as either action.
pub(super) fn single_action(ui: &Ui) -> bool {
    ui.input(|input| {
        let mut releases = 0;
        let mut pressed = 0;
        let mut keys = 0;
        for event in &input.raw.events {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: down,
                    ..
                } => {
                    if *down {
                        pressed += 1
                    } else {
                        releases += 1
                    }
                }
                Event::Key {
                    key: Key::Enter | Key::Space,
                    pressed: true,
                    repeat: false,
                    ..
                } => keys += 1,
                Event::Copy
                | Event::Cut
                | Event::Paste(_)
                | Event::Ime(_)
                | Event::MouseWheel { .. }
                | Event::PointerButton { .. }
                | Event::Key { pressed: true, .. }
                | Event::WindowFocused(false) => return false,
                _ => {}
            }
        }
        input.focused
            && !input.pointer.any_down()
            && matches!((pressed, releases, keys), (0 | 1, 1, 0) | (0, 0, 0 | 1))
    })
}
