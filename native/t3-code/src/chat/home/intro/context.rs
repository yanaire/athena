//! The fork's 24pt context controls live below, not inside, the editor.
//! Truncate the checkout and ref before dropping a permission label or a live diff.
use super::{Align, App, Job, Layout, Rect, Ui, UiBuilder, font, muted, rows, s, tr, vec2};
use crate::{
    chat::mode_label,
    theme::{accent, ink, pale},
};
use egui::{
    Color32, Painter, Pos2, Response, Sense, Shape, Stroke, StrokeKind, WidgetInfo, WidgetType,
    text::LayoutJob,
};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Mark {
    Folder,
    Branch,
    Lock,
    Edit,
    Auto,
    Full,
    Unknown,
}

fn permission(mode: &str) -> Mark {
    match mode {
        "approval-required" => Mark::Lock,
        "auto-accept-edits" => Mark::Edit,
        "auto" => Mark::Auto,
        "full-access" => Mark::Full,
        _ => Mark::Unknown,
    }
}

fn glyph(p: &Painter, at: Pos2, mark: Mark, color: Color32) {
    let stroke = Stroke::new(1_f32, color);
    let xy = |x, y| at + vec2(x, y);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| xy(x, y)).collect(),
            stroke,
        ));
    };
    match mark {
        Mark::Folder => line(&[
            (-5., 3.),
            (-5., -4.),
            (-1.5, -4.),
            (0., -2.5),
            (5., -2.5),
            (5., 3.),
            (4., 4.),
            (-4., 4.),
            (-5., 3.),
        ]),
        Mark::Branch => {
            line(&[(-3., -4.5), (-3., 1.5)]);
            line(&[(3., -1.5), (2.7, 0.), (1., 2.), (-1.5, 2.8)]);
            p.circle_stroke(xy(-3., 3.), 1.5, stroke);
            p.circle_stroke(xy(3., -3.), 1.5, stroke);
        }
        Mark::Lock => {
            p.rect_stroke(
                Rect::from_min_max(xy(-4.5, -0.5), xy(4.5, 5.)),
                1.,
                stroke,
                StrokeKind::Middle,
            );
            line(&[
                (-2.5, -0.5),
                (-2.5, -3.),
                (-2., -4.),
                (-1., -4.9),
                (1., -4.9),
                (2., -4.),
                (2.5, -3.),
                (2.5, -0.5),
            ]);
        }
        Mark::Edit => {
            line(&[
                (-5., 3.),
                (-4., 0.),
                (2., -5.),
                (4., -3.),
                (-2., 2.),
                (-5., 3.),
            ]);
            line(&[(-2., 5.), (5., 5.)]);
        }
        Mark::Auto | Mark::Full => {
            line(&[
                (-4., -3.),
                (0., -5.),
                (4., -3.),
                (4., 1.),
                (3., 3.),
                (0., 5.),
                (-3., 3.),
                (-4., 1.),
                (-4., -3.),
            ]);
            if mark == Mark::Full {
                line(&[(-5., -5.), (5., 5.)]);
            } else {
                line(&[(-2., 0.), (-0.5, 1.5), (2., -1.5)]);
            }
        }
        Mark::Unknown => {
            p.circle_stroke(at, 5., stroke);
            line(&[(0., -3.), (0., 1.)]);
            p.circle_filled(xy(0., 3.), 0.6, color);
        }
    }
}

fn label(ui: &Ui, text: &str, color: Color32) -> LayoutJob {
    let mut job =
        LayoutJob::simple_singleline(text.to_owned(), font(ui.painter(), 12., false), color);
    job.sections[0].format.line_height = Some(16.);
    job
}

fn desired(ui: &Ui, text: &str) -> f32 {
    34. + ui
        .painter()
        .layout_job(label(ui, text, muted()))
        .size()
        .x
        .ceil()
}

struct Slots {
    checkout: Rect,
    changes: Rect,
    branch: Rect,
    mode: Rect,
}

fn slots(area: Rect, checkout: f32, branch: f32, mode: f32, dirty: bool) -> Slots {
    let gap = 4.;
    let mode_width = mode.min((area.width() - 2. * gap - 56.).max(0.));
    let room = area.width() - mode_width - 2. * gap;
    let diff = if dirty {
        (room - 56.).clamp(0., 108.)
    } else {
        0.
    };
    let branch_width = branch.min(136.).min((room - diff - checkout).max(28.));
    let left_width = checkout.min((room - diff - branch_width).max(28.));
    let cut = |start, width| {
        Rect::from_min_size(egui::pos2(start, area.top()), vec2(width, area.height()))
    };
    let checkout = cut(area.left(), left_width);
    let mode = cut(area.right() - mode_width, mode_width);
    let branch = cut(mode.left() - gap - branch_width, branch_width);
    let changes = Rect::from_min_max(checkout.right_top() + vec2(gap, 0.), branch.left_bottom());
    Slots {
        checkout,
        changes,
        branch,
        mode,
    }
}

fn button(ui: &mut Ui, rect: Rect, mark: Mark, title: &str, hint: &str) -> Response {
    let r = ui.interact(rect, ui.id().with((mark, title)), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), hint));
    let p = ui.painter().with_clip_rect(rect);
    let active = r.hovered() || r.has_focus();
    if active {
        p.rect_filled(rect, 6., pale());
    }
    if r.has_focus() {
        p.rect_stroke(rect, 6., Stroke::new(1_f32, accent()), StrokeKind::Inside);
    }
    let color = if active { ink() } else { muted() };
    // Short translations can fit at natural width even when an English label
    // would have collapsed here. Never discard the visible permission state.
    let compact = rect.width() < 58. && rect.width() < desired(ui, title);
    let center = if compact {
        rect.center()
    } else {
        rect.left_center() + vec2(14., 0.)
    };
    glyph(&p, center, mark, color);
    if !compact {
        let mut job = label(ui, title, color);
        job.wrap.max_width = rect.width() - 34.;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = p.layout_job(job);
        p.galley(
            rect.left_center() + vec2(26., -galley.size().y / 2.),
            galley,
            color,
        );
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
}

pub(super) fn draw(app: &mut App, ui: &mut Ui, composer: Rect) {
    let rail = Rect::from_min_size(
        composer.left_bottom() + vec2(8., 8.),
        vec2(composer.width() - 16., 24.),
    );
    let mut line = ui.new_child(
        UiBuilder::new()
            .id_salt(("new-thread-context", app.generation))
            .max_rect(rail)
            .layout(Layout::left_to_right(Align::Center)),
    );
    line.set_clip_rect(rail.intersect(ui.clip_rect()));
    if app.voice.busy()
        || app.jobs.busy(Job::Attachment)
        || app.jobs.busy(Job::Create)
        || app.jobs.busy(Job::Mutate)
    {
        line.disable();
    }
    let checkout = tr("Current checkout", "현재 작업 폴더");
    let branch = s(&app.git, "refName");
    let reference = if branch.is_empty() {
        tr("Select ref", "브랜치 선택")
    } else {
        branch
    };
    let mode = mode_label(&app.runtime);
    let dirty = !rows(&app.git["workingTree"], "files").is_empty();
    let lanes = slots(
        rail,
        desired(&line, checkout),
        desired(&line, reference),
        desired(&line, mode),
        dirty,
    );
    let left = button(
        &mut line,
        lanes.checkout,
        Mark::Folder,
        checkout,
        tr("Choose workspace and branch", "작업 폴더 및 브랜치 선택"),
    );
    let right = button(
        &mut line,
        lanes.branch,
        Mark::Branch,
        reference,
        &crate::locale::message!("Branch: {reference}", "브랜치: {reference}"),
    );
    let permissions = button(
        &mut line,
        lanes.mode,
        permission(&app.runtime),
        mode,
        &crate::locale::message!("Permissions: {mode}", "권한: {mode}"),
    );
    if permissions.enabled() {
        egui::Popup::menu(&permissions).show(|ui| {
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                app.permission_control(ui);
            });
        });
    }
    // Git status can arrive between mouse down and release. Keep the editor
    // fixed and provide access to the existing diff in its own clipped lane.
    if dirty {
        let mut diff = line.new_child(
            UiBuilder::new()
                .id_salt("changes")
                .max_rect(lanes.changes)
                .layout(Layout::left_to_right(Align::Center)),
        );
        diff.set_clip_rect(lanes.changes.intersect(line.clip_rect()));
        if super::super::super::composer_layout::changes_clicked(&mut diff, &app.git) {
            app.toggle_panel(crate::panels::Panel::Diff);
        }
    }
    if left.clicked() || right.clicked() {
        app.show_branches();
    }
}

#[cfg(test)]
mod tests;
