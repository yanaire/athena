//! A new Rust thread already has a SQLite row, unlike the fork's local draft.
//! Only the transient first visit may use the draft layout. Never infer one
//! just because the current timeline is empty, or replace any server state.
use super::{idle, rows};
use crate::{
    app::{App, s},
    inbox::chrome::paint::project_name,
    jobs::Job,
    locale::{is_ko, tr},
    theme::{heading::font, ink, muted},
};
use egui::{Align, Layout, Rect, RichText, Ui, UiBuilder, vec2};
use serde_json::Value;

fn fresh(row: &Value) -> bool {
    row["deletedAt"].is_null()
        && row["latestUserMessageAt"].is_null()
        && row["latestRun"].is_null()
        // The server's shell is flat. It can receive new activity before
        // the complete thread arrives, even without a user-authored turn.
        && row["latestRunId"].is_null()
        && row["activeRunId"].is_null()
        && row["pendingRuntimeRequest"].is_null()
        && row["latestVisibleMessage"].is_null()
        && (row["status"].is_null() || row["status"] == "idle")
        && ["itemCount", "visibleItemCount"]
            .iter()
            .all(|k| row[*k].is_null() || row[*k] == 0)
        && row["worktreePath"].is_null()
        && row["guestShare"].is_null()
        && row["handoff"]["state"].is_null()
        && matches!(s(row, "title"), "" | "New thread" | "새 대화")
}

fn top(lane: Rect, height: f32) -> Option<f32> {
    // ChatView: the composer anchor starts at max(0, 50% - 5rem).
    // A tall draft, keyboard zoom or a small split view should dock instead
    // of clipping the draft, its status controls or its submit action.
    if lane.width() < 356. || lane.height() < 360. || !height.is_finite() {
        return None;
    }
    let y = (lane.center().y - 80.).min(lane.bottom() - height - 48.);
    (y >= lane.top() + if lane.width() < 496. { 159. } else { 120. }).then_some(y)
}

pub(in crate::chat) fn placement(app: &App, lane: Rect, height: f32) -> Option<f32> {
    if !app.fresh_composer
        || !idle(&app.detail)
        || app.sending.is_some()
        || app.jobs.busy(Job::Send)
        || app.jobs.busy(Job::Setup)
        || !rows(&app.detail, "runs").is_empty()
        || !rows(&app.detail, "subagents").is_empty()
        || app.worktree_strategy().is_some()
    {
        return None;
    }
    let target = app.command_target()?;
    target.resolve()?;
    if !fresh(&app.detail["thread"]) || !fresh(target.row) {
        return None;
    }
    top(lane, height)
}

// The fork tracks the large line at -0.025em. egui skips the first
// glyph of every style run, so use a slightly tighter, size-relative
// advance on the title only. Both fit checks and paint use this value.
fn tracking(size: f32) -> f32 {
    -0.03 * size
}

fn heading(p: &egui::Painter, project: &str) -> egui::text::LayoutJob {
    let (before, after) = if is_ko() {
        ("", "에서 무엇을 연구할까요?")
    } else {
        ("What should we explore in ", "?")
    };
    // Keep this one text run for accessibility and for exact fit checks.
    // Project text is data, never parsed as markup or as a format string.
    let mut job = egui::text::LayoutJob::default();
    for (text, medium) in [(before, false), (project, true), (after, false)] {
        if !text.is_empty() {
            let mut f = egui::TextFormat::simple(font(p, 30., medium), ink());
            f.line_height = Some(36.);
            f.extra_letter_spacing = tracking(30.);
            job.append(text, 0., f);
        }
    }
    job
}

fn centered(p: &egui::Painter, x: f32, bottom: f32, job: egui::text::LayoutJob) -> f32 {
    let g = p.layout_job(job);
    let top = bottom - g.size().y;
    p.galley(egui::pos2(x - g.size().x / 2., top), g, ink());
    top
}

pub(in crate::chat) fn hero(ui: &mut Ui, project: &Value) {
    let name = project_name(project);
    let lane = ui.available_rect_before_wrap();
    let p = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
    let mut y = lane.bottom() - 6.;
    let width = lane.width().max(1.);
    // The same invitation as the fork; never claim the offline sample
    // can execute real research tools.
    let subtitle = tr(
        "Send a topic or file in chat. Explore this project with your model. Research tools are not connected.",
        "대화에 연구 주제나 파일을 보내세요. 이 빌드에는 연구 도구가 연결되어 있지 않아요.",
    );
    let mut job = egui::text::LayoutJob::simple(
        subtitle.into(),
        font(&p, 14., false),
        muted(),
        (width - 32.).clamp(1., 512.),
    );
    job.halign = Align::Center;
    job.sections[0].format.line_height = Some(22.75);
    let g = p.layout_job(job);
    y -= g.size().y;
    p.galley(egui::pos2(lane.center().x, y), g, muted());
    y -= 8.;
    let screen = ui.ctx().content_rect();
    let x = lane.center().x;
    let full = p.layout_job(heading(&p, name));
    let small_height = screen.height() <= 448.;
    if screen.width() >= 1024. && !small_height && full.size().x <= width {
        p.galley(
            egui::pos2(x - full.size().x / 2., y - full.size().y),
            full,
            ink(),
        );
    } else {
        // At smaller widths the fork breaks the project onto its own line;
        // an oversized name must not displace the composer or overflow it.
        let mut project =
            egui::text::LayoutJob::simple_singleline(name.into(), font(&p, 16., true), ink());
        project.wrap.max_width = width;
        project.wrap.max_rows = 1;
        project.wrap.break_anywhere = true;
        project.sections[0].format.line_height = Some(24.);
        let y = centered(&p, x, y, project) - 8.;
        let size = if screen.width() < 640. { 24. } else { 30. };
        let height = if size == 24. { 32. } else { 36. };
        if !small_height && y - lane.top() >= height {
            let mut job = egui::text::LayoutJob::simple_singleline(
                tr("What should we explore?", "무엇을 연구할까요?").into(),
                font(&p, size, false),
                ink(),
            );
            job.sections[0].format.line_height = Some(height);
            job.sections[0].format.extra_letter_spacing = tracking(size);
            job.wrap.max_width = width;
            job.wrap.max_rows = 1;
            centered(&p, x, y, job);
        }
    }
}

pub(in crate::chat) fn controls(app: &mut App, ui: &mut Ui, composer: Rect) {
    let rail = Rect::from_min_size(
        composer.left_bottom() + vec2(11., 5.),
        vec2(composer.width() - 22., 32.),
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
    line.spacing_mut().button_padding = vec2(4., 2.);
    line.spacing_mut().item_spacing.x = 6.;
    let view = |label: &str| RichText::new(label).size(12.).color(muted());
    if line
        .add(egui::Button::new(view(tr("Current checkout", "현재 작업 폴더"))).frame(false))
        .on_hover_text(tr(
            "Choose workspace and branch",
            "작업 폴더 및 브랜치 선택",
        ))
        .clicked()
    {
        app.show_branches();
    }
    // Git may settle between hover and mouse down. Keep the actual editor
    // stationary, and surface the live diff from this same context strip.
    if super::super::composer_layout::changes_clicked(&mut line, &app.git) {
        app.toggle_panel(crate::panels::Panel::Diff);
    }
    line.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let label = if app.runtime == "approval-required" {
            tr("Supervised", "승인 필요")
        } else {
            super::super::mode_label(&app.runtime)
        };
        ui.menu_button(view(label), |ui| {
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                app.permission_control(ui);
            });
        });
        let branch = s(&app.git, "refName");
        let ref_label = if branch.is_empty() {
            tr("Select ref", "브랜치 선택")
        } else {
            branch
        };
        let w = ui.available_width().clamp(0., 136.);
        if w > 58.
            && ui
                .add_sized(
                    [w.min(94.), 24.],
                    egui::Button::new(view(ref_label)).frame(false).truncate(),
                )
                .on_hover_text(ref_label)
                .clicked()
        {
            app.show_branches();
        }
    });
}

#[cfg(test)]
mod tests;
