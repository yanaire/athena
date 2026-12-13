use crate::{
    Labels,
    paint::{Colors, Glyph, highlight, wrap},
};
use egui::{Color32, Sense, Ui, WidgetInfo, WidgetType, pos2, vec2};
use t3_mobile_state::{
    Shell,
    home::{Group, Row, RowStatus},
};

fn status(row: &Row<'_>, colors: Colors) -> (&'static str, Color32) {
    use RowStatus::*;
    match row.status {
        Connecting => ("Connecting", colors.muted),
        Reconnecting => ("Reconnecting", colors.muted),
        Offline => ("Offline", colors.muted),
        Approval => ("Needs approval", colors.warning),
        Input => ("Needs input", colors.warning),
        Request => ("Request", colors.warning),
        Preparing => ("Preparing", colors.accent),
        Working => ("Working", colors.accent),
        Waiting => ("Waiting", colors.muted),
        Failed => ("Failed", colors.danger),
        Limited => ("Usage limit", colors.danger),
        Ready if row.unread => ("Unread", colors.accent),
        Ready => ("", colors.muted),
    }
}

fn source_label(shell: Shell) -> &'static str {
    match shell {
        Shell::Cached => "Cached",
        Shell::Synchronizing => "Syncing",
        Shell::Live | Shell::Empty => "",
    }
}

fn joined(labels: &[&str]) -> String {
    labels
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(crate) fn show(
    ui: &mut Ui,
    row: &Row<'_>,
    labels: Labels<'_>,
    selected: bool,
    scale: f32,
    colors: Colors,
) -> bool {
    let title = if row.thread.title.trim().is_empty() {
        "Untitled thread"
    } else {
        row.thread.title.as_str()
    };
    let (status, tint) = status(row, colors);
    let source = source_label(row.source);
    let pinned = row.group == Group::Pinned;
    let content = ui.available_width() - 40.;
    let indent = 28.;
    let width = content - indent;
    let time = wrap(
        ui.painter(),
        labels.time,
        12. * scale,
        width * 0.30,
        colors.muted,
        1,
    );
    let title_width = width
        - if labels.time.is_empty() {
            0.
        } else {
            time.size().x + 10.
        };
    let heading = wrap(ui.painter(), title, 16. * scale, title_width, colors.fg, 2);
    // At large accessibility sizes the action status takes priority over provider decoration.
    let provider = if status.is_empty() {
        labels.provider
    } else {
        status
    };
    let badge = wrap(ui.painter(), provider, 13. * scale, width * 0.63, tint, 1);
    let detail = joined(&[source, labels.environment]);
    let subtitle = wrap(
        ui.painter(),
        &detail,
        13. * scale,
        (width - badge.size().x - 10.).max(0.),
        colors.muted,
        1,
    );
    let h = (heading.size().y + badge.size().y.max(subtitle.size().y) + 30.).max(68.);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), h + 4.));
    let rect = rect.shrink2(vec2(8., 2.));
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("thread", &row.thread.key)),
        Sense::click(),
    );
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Button,
            response.enabled(),
            selected,
            joined(&[
                if pinned { "Pinned" } else { "" },
                title,
                labels.environment,
                source,
                status,
                labels.provider,
                labels.time,
            ]),
        )
    });
    highlight(ui, &response, selected, colors);
    if ui.is_rect_visible(rect) {
        let p = ui.painter_at(rect);
        let x = rect.left() + 12.;
        let top = rect.top() + 11.;
        let y = top + 10. * scale;
        let right = rect.right() - 12.;
        let next = top + heading.size().y + 6.;
        (if pinned { Glyph::Pin } else { Glyph::Folder }).draw(&p, pos2(x + 9., y), colors.muted);
        p.galley(pos2(x + indent, top), heading, colors.fg);
        p.galley(
            pos2(right - time.size().x, y - time.size().y / 2.),
            time,
            colors.muted,
        );
        if row.unread {
            p.circle_filled(pos2(x + 9., next + badge.size().y / 2.), 3.5, colors.accent);
        }
        p.galley(pos2(x + indent, next), subtitle, colors.muted);
        p.galley(pos2(right - badge.size().x, next), badge, tint);
    }
    response.clicked()
}
