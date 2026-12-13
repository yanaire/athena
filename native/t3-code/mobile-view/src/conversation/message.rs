//! Text and attachment indicators only. The state projection already removed structured
//! inputs and provider envelopes. Never parse a link, read a file or execute a command.
use super::{Colors, note};
use crate::paint::wrap;
use egui::{Color32, FontId, Rect, Ui, pos2, vec2};
use t3_mobile_state::timeline::{Body, Bubble, Delivery, Role};

const EDGE: f32 = 16.;
const PADDING: f32 = 12.25;

fn attribution(ui: &mut Ui, text: &str, scale: f32, color: Color32) {
    let label = wrap(
        ui.painter(),
        text,
        12. * scale,
        ui.available_width() - 2. * EDGE - 8.,
        color,
        1,
    );
    let (_, space) = ui.allocate_space(vec2(ui.available_width(), label.size().y + 4.));
    if ui.is_rect_visible(space) {
        ui.painter().galley(
            pos2(space.right() - EDGE - 4. - label.size().x, space.top()),
            label,
            color,
        );
    }
}

fn guest_name(name: Option<&str>) -> String {
    name.filter(|s| !s.trim().is_empty())
        .map_or_else(|| "Guest".into(), |n| format!("Guest · {n}"))
}

pub(super) fn guest(ui: &mut Ui, name: Option<&str>, words: &str, scale: f32, colors: Colors) {
    attribution(ui, &guest_name(name), scale, colors.muted);
    content(ui, words, false, false, scale, colors);
    attribution(ui, "Pending approval", scale, colors.warning);
    ui.add_space(8.);
}

pub(super) fn bubble(ui: &mut Ui, bubble: Bubble<'_>, scale: f32, colors: Colors) {
    let text = match bubble.body {
        Body::Text(s) => s,
        Body::Structured => "Context attached",
    };
    let assistant = bubble.role == Role::Assistant;
    if text.trim().is_empty() && !bubble.attachments {
        if assistant && bubble.streaming {
            note(ui, "Responding…", scale, colors.muted);
        }
        return;
    }
    match bubble.role {
        Role::Guest { name } => attribution(ui, &guest_name(Some(name)), scale, colors.muted),
        Role::T3Code => attribution(ui, "Sent by T3 Code", scale, colors.muted),
        Role::Agent => attribution(ui, "Agent", scale, colors.muted),
        Role::Automation => attribution(ui, "Automation", scale, colors.muted),
        Role::Assistant | Role::User => {}
    }
    content(ui, text, assistant, bubble.attachments, scale, colors);
    if assistant {
        if bubble.streaming {
            note(ui, "Responding…", scale, colors.muted);
        }
        ui.add_space(18.);
        return;
    }
    if bubble.steer && !bubble.continues_steer {
        attribution(ui, "Steer", scale, colors.muted);
    }
    if matches!(
        bubble.delivery,
        Some(Delivery::Queued { show_label: true } | Delivery::Creation)
    ) {
        attribution(ui, "Pending", scale, colors.muted);
    }
    ui.add_space(if bubble.grouped_with_next { 4. } else { 8. });
}

fn content(
    ui: &mut Ui,
    text: &str,
    assistant: bool,
    attachments: bool,
    scale: f32,
    colors: Colors,
) {
    let width = ui.available_width() - 2. * EDGE;
    let max = if assistant {
        width - 7.
    } else {
        width * 0.85 - 2. * PADDING
    };
    let body = (!text.trim().is_empty()).then(|| {
        let mut job = egui::text::LayoutJob::simple(
            text.into(),
            FontId::proportional(16. * scale),
            colors.fg,
            max,
        );
        // Native mobile body typography uses 16 pt type in a 23 pt line box.
        job.sections[0].format.line_height = Some((23. * scale).round().max(18.));
        ui.painter().layout_job(job)
    });
    let attachment = attachments.then(|| {
        wrap(
            ui.painter(),
            "Attachment",
            13. * scale,
            max,
            colors.muted,
            1,
        )
    });
    let mut size = body.as_ref().map_or_else(egui::Vec2::default, |g| g.size());
    if let Some(g) = &attachment {
        size.x = size.x.max(g.size().x);
        size.y += g.size().y + if body.is_some() { 5. } else { 0. };
    }
    let padding = if assistant { 0. } else { 10. };
    let (_, space) = ui.allocate_space(vec2(ui.available_width(), size.y + 2. * padding));
    if !ui.is_rect_visible(space) {
        return;
    }
    let right = space.right() - EDGE;
    let mut x = space.left() + EDGE + 3.5;
    let mut top = space.top() + padding;
    if !assistant {
        x = right - size.x - PADDING;
        let bg = Rect::from_min_max(pos2(x - PADDING, space.top()), pos2(right, space.bottom()));
        ui.painter().rect_filled(bg, 20, super::surface(ui, colors));
    }
    if let Some(file) = attachment {
        let h = file.size().y;
        ui.painter().galley(pos2(x, top), file, colors.muted);
        top += h + 5.;
    }
    if let Some(galley) = body {
        ui.painter().galley(pos2(x, top), galley, colors.fg);
    }
}
