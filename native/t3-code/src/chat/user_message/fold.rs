//! The fork folds at twice the height of an 11rem preview. These are
//! logical points: native UI zoom scales the preview and its text together.
use super::*;
use egui::{Color32, Galley, Id, Mesh, Rect, Response};
use std::sync::Arc;

const PREVIEW: f32 = 11. * 16.;

fn label(ui: &mut Ui, body: Arc<Galley>, width: Option<f32>, mark: Mark<'_>) -> Response {
    let draw = |ui: &mut Ui| {
        if !mark.active() {
            return ui.label(body);
        }
        let mark = mark.background(ui);
        let response = ui.label(body.clone());
        // Match Label::layout_in_ui for a precomputed Galley: justified
        // responses can be wider than the selectable text itself.
        let rect = ui
            .layout()
            .align_size_within_rect(body.size(), response.rect);
        let pos = match body.job.halign {
            Align::LEFT => rect.left_top(),
            Align::Center => rect.center_top(),
            Align::RIGHT => rect.right_top(),
        };
        mark.paint(ui, pos, &body);
        response
    };
    if let Some(width) = width {
        ui.set_min_width(width);
        ui.with_layout(Layout::top_down(Align::LEFT), draw).inner
    } else {
        draw(ui)
    }
}

// A clipped or elided egui Label copies its *entire* galley on full
// selection. Give it a distinct, selectable prefix of complete rendered
// lines instead. Only the explicit Copy action uses the entire prompt.
fn preview(ui: &Ui, body: &Galley) -> Option<Arc<Galley>> {
    let [section] = body.job.sections.as_slice() else {
        return None;
    };
    let count = body.rows.partition_point(|row| row.max_y() <= PREVIEW);
    let (last, lines) = body.rows[..count].split_last()?;
    let chars = lines
        .iter()
        .map(|line| line.char_count_including_newline())
        .sum::<usize>()
        + last.char_count_excluding_newline();
    let end = body.text().char_indices().nth(chars)?.0;
    let mut job = egui::text::LayoutJob::single_section(
        body.text()[..end].to_owned(),
        section.format.clone(),
    );
    job.wrap = body.job.wrap.clone();
    let short = ui.painter().layout_job(job);
    (!short.elided && short.size().y <= PREVIEW).then_some(short)
}

fn fade(ui: &Ui, area: Rect) {
    let bg = bubble_color(ui.visuals().dark_mode);
    let mut mesh = Mesh::default();
    let top = area.bottom() - 28_f32.min(area.height());
    for x in [area.left(), area.right()] {
        mesh.colored_vertex(egui::pos2(x, top), Color32::TRANSPARENT);
        mesh.colored_vertex(egui::pos2(x, area.bottom()), bg);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(mesh);
}

pub(super) fn show(
    ui: &mut Ui,
    body: Arc<Galley>,
    width: Option<f32>,
    owner: Option<Id>,
    reveal: bool,
    mark: Mark<'_>,
) {
    let slot = ui.id().with("expanded-own-prompt");
    let Some(owner) = owner.filter(|_| body.size().y >= 2. * PREVIEW) else {
        label(ui, body, width, mark);
        return;
    };
    let key = owner.with(body.text());
    let was_expanded = ui.data(|d| d.get_temp::<Id>(slot) == Some(key));
    let short = (!was_expanded).then(|| preview(ui, &body)).flatten();
    let expanded = was_expanded
        || (reveal
            && !short
                .as_ref()
                .is_some_and(|g| mark.covered_by_preview(g.text())));
    // Separate selection and button IDs across edits, visits and modes.
    let response = ui
        .push_id((key, expanded), |ui| {
            if expanded {
                label(ui, body, width, mark);
            } else if let Some(short) = short {
                ui.set_min_width(body.size().x);
                let shown = label(ui, short, width, mark);
                fade(ui, shown.rect);
                ui.add_space(PREVIEW - shown.rect.height());
            } else {
                label(ui, body, width, mark);
                return None;
            }
            let hint = if expanded {
                crate::locale::tr("Show less", "간략히 보기")
            } else {
                crate::locale::tr("Show full message", "전체 메시지 표시")
            };
            ui.add_space(2.);
            Some(
                ui.add(
                    egui::Button::new(RichText::new(hint).size(12.).color(muted()))
                        .small()
                        .wrap()
                        .frame(false),
                ),
            )
        })
        .inner;
    let toggle = response.is_some_and(|r| {
        r.clicked()
            && !reveal
            && ui.clip_rect().contains(r.rect.center())
            && (!r.clicked_by(egui::PointerButton::Primary)
                || r.interact_pointer_pos()
                    .is_some_and(|pos| r.interact_rect.contains(pos)))
            && copy::single_action(ui)
    });
    if expanded != toggle {
        ui.data_mut(|d| d.insert_temp(slot, key));
    } else {
        ui.data_mut(|d| d.remove::<Id>(slot));
    }
    if toggle {
        ui.ctx().request_repaint();
    }
}
