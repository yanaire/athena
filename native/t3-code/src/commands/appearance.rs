//! Advance the preference itself: system may happen to look light or dark.
//! The transient notice is not a success claim about persistence.
use crate::{
    locale::tr,
    theme::{border, ink, surface},
};
use egui::{Context, Event, FontId, Id, LayerId, Order, Rect, Stroke, StrokeKind, pos2, vec2};
use std::time::Duration;

pub(super) struct Notice {
    mode: &'static str,
    since: f64,
}

pub(super) fn clean_chord(ctx: &Context) -> bool {
    ctx.input(|i| {
        i.focused
            && !i.pointer.any_down()
            && i.raw.dropped_files.is_empty()
            && i.raw.events.iter().all(|e| {
                matches!(
                    e,
                    Event::Key { .. } | Event::PointerMoved(_) | Event::MouseMoved(_)
                )
            })
    })
}

pub(super) fn cycle(ctx: &Context, preference: &mut String) -> Notice {
    let mode = match preference.as_str() {
        "light" => "dark",
        "dark" => "system",
        _ => "light",
    };
    *preference = mode.into();
    ctx.request_repaint();
    Notice {
        mode,
        since: ctx.input(|i| i.time),
    }
}

pub(super) fn paint(ctx: &Context, preference: &str, slot: &mut Option<Notice>) {
    let Some(n) = slot else { return };
    let age = ctx.input(|i| i.time) - n.since;
    if preference != n.mode || !(0.0..1.5).contains(&age) {
        *slot = None;
        return;
    }
    ctx.request_repaint_after(Duration::from_secs_f64(1.5 - age));
    if ctx.memory(|m| m.top_modal_layer().is_some()) || egui::Popup::is_any_open(ctx) {
        return;
    }
    let label = match n.mode {
        "light" => tr("Appearance: Light", "모양: 라이트"),
        "dark" => tr("Appearance: Dark", "모양: 다크"),
        _ => tr("Appearance: System", "모양: 시스템"),
    };
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("appearance-cycle")));
    let text = painter.layout_no_wrap(label.into(), FontId::proportional(14.), ink());
    let screen = ctx.content_rect().shrink(12.);
    let size = text.size() + vec2(24., 14.);
    if size.x > screen.width() || size.y + 52. > screen.height() {
        return;
    }
    let rect = Rect::from_min_size(
        pos2(screen.center().x - size.x * 0.5, screen.top() + 52.),
        size,
    );
    painter.rect(
        rect,
        8.,
        surface(),
        Stroke::new(1.0_f32, border()),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(12., 7.), text, ink());
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput, Shape, Theme};
    #[test]
    fn cycle_follows_the_preference_independent_of_system_and_replaces_one_passive_notice() {
        for theme in [Theme::Light, Theme::Dark] {
            let ctx = Context::default();
            let mut pref = String::from("system");
            let mut note = None;
            let id = Id::new("untouched-editor");
            for (at, step, want, shown) in [
                (1., true, "light", true),
                (1.1, true, "dark", true),
                (1.2, true, "system", true),
                (2.699, false, "system", true),
                (2.7, false, "system", false),
            ] {
                let mut once = step;
                let output = ctx.run(
                    RawInput {
                        time: Some(at),
                        system_theme: Some(theme),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 256.))),
                        ..Default::default()
                    },
                    |ctx| {
                        ctx.memory_mut(|m| m.request_focus(id));
                        if std::mem::take(&mut once) {
                            note = Some(cycle(ctx, &mut pref));
                        }
                        paint(ctx, &pref, &mut note);
                        assert!(ctx.memory(|m| m.has_focus(id)));
                    },
                );
                assert_eq!(pref, want);
                assert_eq!(note.is_some(), shown);
                assert_eq!(
                    output
                        .shapes
                        .iter()
                        .filter(|p| matches!(p.shape, Shape::Text(_)))
                        .count(),
                    usize::from(shown)
                );
                assert!(output.platform_output.commands.is_empty());
            }
        }
    }

    #[test]
    fn changing_the_mode_in_settings_immediately_dismisses_an_older_notice() {
        let ctx = Context::default();
        let mut note = Some(cycle(&ctx, &mut String::from("dark")));
        paint(&ctx, "light", &mut note);
        assert!(note.is_none());
    }
}
