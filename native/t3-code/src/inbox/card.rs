//! Default 16 px sidebar layout: 8 pt inset, 20 pt project line, 4+20 pt
//! title, optional 2+16 pt metadata. Compact mode keeps the old single row.
use super::*;
use egui::{Align2, FontId, Painter, Rect, Response, Sense, Stroke, WidgetInfo, WidgetType, pos2};

#[derive(Clone, Copy)]
pub(super) enum Timing {
    Activity,
    Status,
    Working,
    Waiting,
}

pub(super) struct Layout<'a> {
    project: &'a str,
    pub now: i64,
    search: bool,
}

impl<'a> Layout<'a> {
    pub fn new(shell: &'a Value, t: &Value, now: i64, search: bool) -> Self {
        let id = s(t, "projectId");
        let project = rows(shell, "projects")
            .iter()
            .find(|p| {
                !id.is_empty()
                    && p["id"] == id
                    && p["deletedAt"].is_null()
                    && (t["environmentId"].is_null()
                        || p["environmentId"].is_null()
                        || p["environmentId"] == t["environmentId"])
            })
            .map(|p| s(p, "title").trim())
            .filter(|title| {
                !title.is_empty() && *title != id && !title.contains(['/', '\\', '\n', '\r'])
            })
            .unwrap_or("프로젝트");
        Self {
            project,
            now,
            search,
        }
    }
}

pub(super) struct Details<'a> {
    pub project: &'a str,
    pub description: String,
    pub links: String,
    top: String,
    status: bool,
}

// Only counts are displayed. Never print a repository, tracker key, URL,
// provider identifier or a workspace path as a missing label.
fn linked_counts(t: &Value) -> String {
    let links = rows(t, "pullRequests");
    let visible =
        |v: &Value| v["source"] != "stack-dismissed" && v["number"].as_u64().is_some_and(|n| n > 0);
    // An explicit empty list means unlinked, not a missing legacy field.
    let mut pr = if t.get("pullRequests").is_none() {
        usize::from(visible(&t["linkedPullRequest"]))
    } else {
        links.iter().filter(|v| visible(v)).count()
    };
    let branch = &t["branchPullRequest"];
    if pr == 0
        && visible(branch)
        && !links.iter().any(|link| {
            link["source"] == "stack-dismissed"
                && (link["url"]
                    .as_str()
                    .is_some_and(|url| url.eq_ignore_ascii_case(s(branch, "url")))
                    || (link["number"] == branch["number"]
                        && link["repository"] == branch["repository"]
                        && link["host"] == branch["host"]))
        })
    {
        pr = 1;
    }
    let issues = rows(t, "issues")
        .iter()
        .filter(|v| !s(v, "displayKey").is_empty())
        .count();
    match (pr, issues) {
        (0, 0) => String::new(),
        (n, 0) => format!("PR {n}개"),
        (0, n) => format!("이슈 {n}개"),
        (n, m) => format!("PR {n}개  이슈 {m}개"),
    }
}

impl<'a> Details<'a> {
    pub fn new(t: &Value, layout: Layout<'a>, caption: &str, mode: Timing) -> Self {
        let (relative, activity) =
            activity::last(t, layout.now, !layout.search && awareness::settled(t));
        let status = !layout.search && !matches!(mode, Timing::Activity);
        let elapsed = match mode {
            Timing::Waiting | Timing::Working => {
                activity::elapsed(t, layout.now, matches!(mode, Timing::Waiting))
            }
            _ => None,
        };
        let notice = match elapsed {
            Some(time) => format!("{caption} {time}"),
            None => caption.to_owned(),
        };
        let description = [notice.as_str(), activity.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            project: layout.project,
            description,
            top: if status { notice } else { relative },
            status,
            links: linked_counts(t),
        }
    }
}

fn line(p: &Painter, area: Rect, label: &str, size: f32, color: Color32, right: bool) -> f32 {
    if label.is_empty() || area.width() < 5. {
        return area.right();
    }
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        FontId::proportional(size),
        color,
    );
    job.wrap.max_width = area.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    let pos = if right {
        area.right_center()
    } else {
        area.left_center()
    };
    let align = if right {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let rect = align.anchor_size(pos, galley.size());
    p.with_clip_rect(area).galley(rect.min, galley, color);
    rect.left()
}

pub(super) fn show(
    ui: &mut Ui,
    active: bool,
    ic: Icon,
    title: &str,
    row: &ThreadDecoration<'_>,
    card: &Details<'_>,
) -> Response {
    let footer = row.workers > 0 || !card.links.is_empty();
    let height = if footer { 78. } else { 60. };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    // Match 2 pt on each side of adjacent rows without moving the first row.
    ui.add_space((4. - ui.spacing().item_spacing.y).max(0.));
    let r = ui.interact(rect, row.id, Sense::click());
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            r.enabled(),
            active,
            row.description,
        )
    });
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return r;
    }
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if active || r.hovered() {
        p.rect_filled(rect, 7, if active { pale() } else { hover_fill() });
    }
    if r.has_focus() {
        p.rect_stroke(
            rect,
            7,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    let band = |top: f32, h: f32| {
        Rect::from_min_max(
            rect.left_top() + vec2(10., top),
            rect.right_top() + vec2(-10., top + h),
        )
    };
    let mut header = band(8., 20.);
    let lead = if ic == Icon::Chat { Icon::Folder } else { ic };
    icon(ui, header.left_center() + vec2(8., 0.), lead, muted());
    header.min.x += 22.;
    let slot = Rect::from_min_max(pos2(header.left() + 22., header.top()), header.max);
    let tone = if card.status { text_color() } else { muted() };
    let left = line(&p, slot, &card.top, 12., tone, true);
    header.max.x = left - 6.;
    if let Some(color) = row.dot {
        p.circle_filled(header.right_center() - vec2(3.5, 0.), 3.5, color);
        header.max.x -= 13.;
    }
    line(&p, header, card.project, 12., muted(), false);
    line(
        &p,
        band(32., 20.),
        title,
        14.,
        if active { accent() } else { ink() },
        false,
    );
    if footer {
        let mut bottom = band(54., 16.);
        if !card.links.is_empty() {
            let mut area = bottom;
            if row.workers > 0 {
                area.min.x += 48.;
            }
            bottom.max.x = line(&p, area, &card.links, 12., text_color(), true) - 8.;
        }
        if row.workers > 0 {
            worker_badge(&p, bottom, row.workers);
        }
    }
    r
}
