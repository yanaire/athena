//! A single row is still a single action on the original search result.
//! The short name and parent are presentation only; never reconstruct a
//! workspace path from a truncated label or from two displayed fields.
use super::*;
use egui::{Color32, FontId, Response, Sense, WidgetInfo, WidgetType, pos2, vec2};

fn paint(ui: &Ui, bounds: Rect, text: &str, color: Color32) -> (f32, bool) {
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(12.), color);
    job.wrap.max_width = bounds.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let painter = ui
        .painter()
        .with_clip_rect(bounds.intersect(ui.clip_rect()));
    let layout = painter.layout_job(job);
    let size = layout.size();
    let clipped = layout.elided || size.x > bounds.width();
    painter.galley(
        pos2(bounds.left(), bounds.center().y - size.y / 2.),
        layout,
        color,
    );
    (size.x.min(bounds.width()), clipped)
}

pub(super) fn show(ui: &mut Ui, entry: &Entry, selected: bool) -> Response {
    let size = vec2(ui.available_width().max(1.), 28.);
    let (rect, row) = ui.allocate_exact_size(size, Sense::click());
    row.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            if entry.directory {
                format!("{}/", entry.path)
            } else {
                entry.path.clone()
            },
        )
    });
    if !ui.is_rect_visible(rect) {
        return row;
    }
    let color = ink();
    if selected || row.hovered() {
        ui.painter()
            .rect_filled(rect, 5, if selected { pale() } else { hover_fill() });
    }
    if row.has_focus() {
        ui.painter().rect_stroke(
            rect,
            5,
            egui::Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    let mut content = rect.shrink2(vec2(6_f32.min(rect.width() / 8.), 0.));
    let has_icon = content.width() >= 88.;
    if has_icon {
        icon(
            ui,
            pos2(content.left() + 9., content.center().y),
            if entry.directory {
                Icon::Folder
            } else {
                Icon::Files
            },
            if selected { accent() } else { muted() },
        );
        content.min.x += 24.;
    }
    let (parent, name) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
    let mut title = content;
    let both = !parent.is_empty() && content.width() >= 64.;
    if both {
        title.max.x = content.left() + content.width() * 0.45;
    }
    let folder;
    let label = if entry.directory && !has_icon {
        folder = format!("{name}/");
        &folder
    } else {
        name
    };
    let (used, cut) = paint(ui, title, label, color);
    let parent_cut = if both {
        content.min.x += used + 8.;
        paint(
            ui,
            content,
            parent,
            if selected { text_color() } else { muted() },
        )
        .1
    } else {
        !parent.is_empty()
    };
    if cut || parent_cut {
        row.on_hover_text(&entry.path)
    } else {
        row
    }
}
