//! The main grouped list previews six active threads per folder.
//! It never derives extra rows from the selection or persists disclosure state.
use super::{App, Inbox, chrome::labels, is_ko, navigation, row_release_is_valid, s, tr};
use crate::theme::{Icon, accent, error_color, hover_fill, icon, ink, muted, success, text_color};
use egui::{Id, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use serde_json::Value;
use std::collections::HashMap;
use t3_server::awareness::{self, Phase};

const PREVIEW: usize = 6;

#[derive(Clone, Copy)]
pub(crate) struct Preview {
    pub(super) owner: Id,
    pub(super) current: Option<Id>,
    pub(super) now: i64,
}

pub(crate) struct Folder<'a> {
    pub(crate) first: Option<&'a Value>,
    pub(crate) shown: Vec<&'a Value>,
    pub(crate) hidden: usize,
    pub(crate) collapsed: bool,
    toggle: Option<(Id, bool)>,
    dot: Option<Dot>,
}

// As in the fork, only the highest-priority hidden activity is shown.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Dot {
    Working,
    Unread,
    Failed,
    Attention,
}

impl Dot {
    fn badge(self) -> (egui::Color32, &'static str) {
        match self {
            Self::Attention => (
                egui::Color32::from_rgb(217, 148, 45),
                tr("Needs a response", "응답 필요"),
            ),
            Self::Failed => (error_color(), tr("Failed", "실패")),
            Self::Unread => (success(), tr("Completed (unread)", "완료(읽지 않음)")),
            Self::Working => (accent(), tr("Working", "작업 중")),
        }
    }
}

impl Inbox {
    fn hidden_dot(&self, row: &Value) -> Option<Dot> {
        if self.pending(row) {
            return Some(Dot::Attention);
        }
        match self.phase(row)? {
            Phase::Failed if awareness::unread(row) => Some(Dot::Failed),
            Phase::Completed
                if awareness::unread(row) && awareness::time(row, "lastVisitedAt").is_some() =>
            {
                Some(Dot::Unread)
            }
            Phase::Starting => Some(Dot::Working),
            Phase::Running if row["blockedOnThreadWait"] != true && !awareness::holding(row) => {
                Some(Dot::Working)
            }
            _ => None,
        }
    }
}

impl Folder<'_> {
    pub(crate) fn description(&self, name: &str) -> String {
        match self.dot {
            None => name.to_owned(),
            Some(dot) => format!("{name} · {}", dot.badge().1),
        }
    }

    pub(crate) fn heading(&self, ui: &mut Ui, name: &str, active: bool) -> egui::Response {
        let (rect, r) = ui.allocate_exact_size(
            vec2((ui.available_width() - 39.).max(20.), 31.),
            egui::Sense::click(),
        );
        let color = if active { ink() } else { text_color() };
        icon(ui, rect.left_center() + vec2(10., 0.), Icon::Folder, color);
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let mut title = rect;
        title.min.x += 26.;
        if self.collapsed {
            let count = painter.text(
                title.right_center(),
                egui::Align2::RIGHT_CENTER,
                self.hidden.to_string(),
                egui::FontId::proportional(11.),
                muted(),
            );
            title.max.x = count.left() - 6.;
        }
        if let Some(dot) = self.dot {
            let (fill, _) = dot.badge();
            painter.circle_filled(title.right_center() - vec2(4., 0.), 3., fill);
            title.max.x -= 13.;
        }
        if title.width() >= 5. {
            let mut job = egui::text::LayoutJob::simple_singleline(
                name.to_owned(),
                egui::FontId::proportional(14.),
                color,
            );
            job.wrap.max_width = title.width();
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let galley = painter.layout_job(job);
            let at = title.left_center() - vec2(0., galley.size().y * 0.5);
            painter.with_clip_rect(title).galley(at, galley, color);
        }
        r.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, r.enabled(), self.description(name))
        });
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

// A sole project can lose its heading when expanded, leaving a thread
// under the pointer. Keep only the gesture, never the project or thread.
#[derive(Clone, Copy, Default)]
struct FolderClick {
    origin: egui::Pos2,
    time: f64,
    second: bool,
}
fn click_key(r: &egui::Response) -> Id {
    Id::new(("sidebar-folder-click", r.ctx.viewport_id()))
}

impl App {
    pub(crate) fn folder_toggle(&self, r: &egui::Response) -> bool {
        if !(r.clicked() || r.secondary_clicked())
            || !row_release_is_valid(r)
            || self.composer_covered()
            || self.jobs.busy(super::Job::Handoff)
            || self.jobs.busy(super::Job::MoveThread)
            || r.ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return false;
        }
        // egui synthesizes a click for every repeated Enter or Space.
        // The shared keyboard frame has already reserved IME input.
        let accepted = r.ctx.input(|i| {
            i.focused
                && !i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::Enter | egui::Key::Space,
                            pressed: true,
                            repeat: true,
                            ..
                        }
                    )
                })
        });
        if accepted
            && r.clicked_by(egui::PointerButton::Primary)
            && let Some(origin) = r.interact_pointer_pos()
        {
            let key = click_key(r);
            let click = FolderClick {
                origin,
                time: r.ctx.input(|i| i.time),
                second: false,
            };
            r.ctx.data_mut(|d| d.insert_temp(key, click));
        }
        accepted
    }

    pub(super) fn follows_folder_click(&self, r: &egui::Response, slim: bool) -> bool {
        if !r.clicked_by(egui::PointerButton::Primary) {
            return false;
        }
        let key = click_key(r);
        let Some(mut click) = r.ctx.data_mut(|d| d.remove_temp::<FolderClick>(key)) else {
            return false;
        };
        if slim
            || self.archived
            || !self.settings.prefs.grouped
            || self.inbox.filtered()
            || !self.query.trim().is_empty()
            || !(r.double_clicked() || r.triple_clicked())
        {
            return false;
        }
        // egui counts successive releases by time alone. A deliberate
        // click elsewhere, even immediately afterwards, must still work.
        let now = r.ctx.input(|i| i.time);
        let opts = r.ctx.options(|o| o.input_options);
        if !(0.0..opts.max_double_click_delay).contains(&(now - click.time))
            || !r
                .interact_pointer_pos()
                .is_some_and(|pos| pos.distance(click.origin) <= opts.max_click_dist)
        {
            return false;
        }
        if !click.second {
            click.second = true;
            click.time = now;
            r.ctx.data_mut(|d| d.insert_temp(key, click));
        }
        true
    }

    // Partition once, exactly as keyboard navigation does. Only the painted
    // headers aggregate omissions. Reuse the pins/shelf scope check once
    // across all folders, not a shell scan per hidden row.
    pub(crate) fn project_folders<'a>(
        &self,
        projects: &[Value],
        local: &[&'a Value],
        preview: Option<Preview>,
        searching: bool,
    ) -> Vec<Folder<'a>> {
        let mut hidden = Vec::new();
        let mut folders = projects
            .iter()
            .map(|project| {
                self.inbox
                    .partition_folder(project, local, preview, searching, |row| hidden.push(row))
            })
            .collect::<Vec<_>>();
        if hidden.is_empty()
            || self.pending_sync
            || !self.settings.thread_snapshot_ready()
            || self.archived
            || self.inbox.filtered()
        {
            return folders;
        }
        let env = s(&self.config["environment"], "environmentId");
        let mut dots = HashMap::new();
        for row in navigation::take_scoped(&mut hidden, &self.shell, env, |row| {
            awareness::listed(row) && !navigation::leaving(row) && row["id"] != self.thread
        }) {
            if let Some(dot) = self.inbox.hidden_dot(row) {
                let entry = dots.entry(s(row, "projectId")).or_insert(dot);
                *entry = dot.max(*entry);
            }
        }
        for (project, folder) in projects.iter().zip(&mut folders) {
            folder.dot = dots.get(s(project, "id")).copied();
        }
        folders
    }

    pub(crate) fn folder_preview(&self, now: i64) -> Option<Preview> {
        // The Settled shelf also uses this checked selection in flat mode.
        // Only grouped lists call folder(), which applies the six-row cap.
        if self.archived || !self.query.trim().is_empty() || self.inbox.filtered() {
            return None;
        }
        let current = self
            .command_target()
            .filter(|target| {
                self.settings.thread_snapshot_ready()
                    && target.resolve().is_some()
                    && !super::navigation::leaving(target.row)
                    && !super::navigation::leaving(&target.detail["thread"])
            })
            .map(|target| Id::new((target.project, target.thread)));
        Some(Preview {
            owner: Id::new(s(&self.config["environment"], "environmentId")),
            current,
            now,
        })
    }

    pub(crate) fn show_folder(&mut self, ui: &mut Ui, folder: Folder<'_>) {
        for row in folder.shown {
            self.inbox_row(ui, row);
        }
        let Some((key, all)) = folder.toggle else {
            return;
        };
        let id = ui.make_persistent_id(("sidebar-folder-more", key, all));
        if reveal(ui, id, all, folder.hidden) {
            if all {
                self.inbox.show_all.remove(&key);
            } else {
                self.inbox.show_all.insert(key);
            }
        }
    }
}

pub(super) fn reveal(ui: &mut Ui, id: Id, all: bool, hidden: usize) -> bool {
    let label = if all {
        tr("Show less", "간략히 보기").to_owned()
    } else if is_ko() {
        format!("{}개 더 보기", hidden)
    } else {
        format!("Show {} more", hidden)
    };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 36.));
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), &label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let color = if r.hovered() || r.has_focus() {
            p.rect_filled(rect, 6, hover_fill());
            text_color()
        } else {
            muted()
        };
        let center = rect.left_center() + vec2(18., 0.);
        let dy = if all { -2. } else { 2. };
        for dx in [-4., 4.] {
            p.line_segment(
                [center + vec2(dx, -dy), center + vec2(0., dy)],
                Stroke::new(1.5_f32, color),
            );
        }
        let mut area = rect.shrink2(vec2(10., 0.));
        area.min.x += 26.;
        labels::line(p, area, &label, labels::Face::Title(false), color, false);
    }
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    r.clicked() && row_release_is_valid(&r)
}

impl Inbox {
    // Both drawing and jumps use this slice of the filtered, unpinned rows.
    pub(crate) fn folder<'a>(
        &self,
        project: &Value,
        local: &[&'a Value],
        preview: Option<Preview>,
        searching: bool,
    ) -> Folder<'a> {
        self.partition_folder(project, local, preview, searching, |_| {})
    }

    fn partition_folder<'a>(
        &self,
        project: &Value,
        local: &[&'a Value],
        preview: Option<Preview>,
        searching: bool,
        mut omitted: impl FnMut(&'a Value),
    ) -> Folder<'a> {
        let pid = s(project, "id");
        let collapsed = !searching && self.collapsed.contains(pid);
        let mut shown = local
            .iter()
            .copied()
            .filter(|t| t["projectId"] == pid)
            .collect::<Vec<_>>();
        let first = shown.first().copied();
        let mut hidden = 0;
        let mut toggle = None;
        if let Some(mode) = preview {
            let key = mode
                .owner
                .with((pid, s(project, "workspaceRoot"), s(project, "createdAt")));
            let all = !collapsed && self.show_all.contains(&key);
            let mut active = 0;
            shown.retain(|row| {
                // Parked rows stay outside this preview's count. The current
                // live row is kept even when outside the first six.
                let parked = awareness::snoozed(row, mode.now)
                    || awareness::settled(row)
                    || !row["pinnedAt"].is_null();
                let keep = if parked {
                    !collapsed
                } else {
                    active += 1;
                    !collapsed && active <= PREVIEW
                        || mode.current == Some(Id::new((pid, s(row, "id"))))
                };
                if !keep {
                    hidden += 1;
                    if !all && !parked && !searching {
                        omitted(row);
                    }
                }
                keep || all
            });
            if !collapsed && hidden > 0 {
                toggle = Some((key, all));
            }
        } else if collapsed {
            hidden = shown.len();
            shown.clear();
        }
        Folder {
            first,
            shown,
            hidden,
            collapsed,
            toggle,
            dot: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_clipped_active_rows_except_the_selected_one_contribute() {
        let project = json!({"id":"p","workspaceRoot":"/p"});
        let mut rows = (1..=8)
            .map(|i| json!({"id":i.to_string(),"projectId":"p"}))
            .collect::<Vec<_>>();
        rows.extend([
            json!({"id":"pin","projectId":"p","pinnedAt":"now"}),
            json!({"id":"shelf","projectId":"p","settledOverride":"settled"}),
            json!({"id":"later","projectId":"p","snoozedUntil":"2026-01-01T00:00:00Z"}),
        ]);
        let local = rows.iter().collect::<Vec<_>>();
        let mut inbox = Inbox::default();
        let preview = Some(Preview {
            owner: Id::NULL,
            current: Some(Id::new(("p", "8"))),
            now: 0,
        });
        let omissions = |inbox: &Inbox, preview: Option<Preview>| {
            let mut keys = Vec::new();
            let view = inbox.partition_folder(&project, &local, preview, false, |row| {
                keys.push(s(row, "id"))
            });
            (view.toggle, keys)
        };
        let (toggle, clipped) = omissions(&inbox, preview);
        assert_eq!(clipped, ["7"]);
        inbox.show_all.insert(toggle.unwrap().0);
        assert!(omissions(&inbox, preview).1.is_empty());
        inbox.collapsed.insert("p".into());
        assert_eq!(
            omissions(&inbox, preview).1,
            ["1", "2", "3", "4", "5", "6", "7"]
        );
        assert!(omissions(&inbox, None).1.is_empty());
    }

    #[test]
    fn folder_signals_use_pending_and_unseen_status_not_arrival_order() {
        let inbox = Inbox::default();
        let mut row = json!({"status":"completed","latestRunCompletedAt":"2026-01-01T00:00:04Z"});
        assert_eq!(inbox.hidden_dot(&row), None);
        row["lastVisitedAt"] = json!("2026-01-01T00:00:03Z");
        let done = inbox.hidden_dot(&row);
        row["status"] = json!("failed");
        let failed = inbox.hidden_dot(&row);
        row["lastVisitedAt"] = row["latestRunCompletedAt"].clone();
        assert_eq!(inbox.hidden_dot(&row), None);
        row["status"] = json!("running");
        let busy = inbox.hidden_dot(&row);
        row["blockedOnThreadWait"] = json!(true);
        assert_eq!(inbox.hidden_dot(&row), None);
        row["pendingRuntimeRequest"] = json!({"kind":"user_input"});
        let request = inbox.hidden_dot(&row);
        assert_eq!(
            [busy, done, failed, request],
            [
                Some(Dot::Working),
                Some(Dot::Unread),
                Some(Dot::Failed),
                Some(Dot::Attention)
            ]
        );
        assert!(busy < done && done < failed && failed < request);
    }

    #[test]
    fn the_open_tail_row_is_not_hidden_or_double_counted() {
        let project = json!({"id":"p","workspaceRoot":"/p"});
        let rows = (1..=10)
            .map(|i| json!({"id":i.to_string(),"projectId":"p"}))
            .collect::<Vec<_>>();
        let local = rows.iter().collect::<Vec<_>>();
        let mut inbox = Inbox::default();
        let preview = Some(Preview {
            owner: Id::NULL,
            current: Some(Id::new(("p", "9"))),
            now: 0,
        });
        let view = |inbox: &Inbox| inbox.folder(&project, &local, preview, false);
        let folder = view(&inbox);
        let (key, false) = folder.toggle.unwrap() else {
            panic!("expected a reveal button")
        };
        assert_eq!(folder.hidden, 3);
        assert_eq!(
            folder.shown,
            [
                &rows[0], &rows[1], &rows[2], &rows[3], &rows[4], &rows[5], &rows[8]
            ]
        );
        inbox.show_all.insert(key);
        assert_eq!(view(&inbox).shown, local);
        assert_eq!(view(&inbox).toggle, Some((key, true)));
        inbox.collapsed.insert("p".into());
        assert_eq!(view(&inbox).shown, [&rows[8]]);
        assert_eq!(view(&inbox).hidden, 9);
        assert!(view(&inbox).toggle.is_none());
        assert!(
            inbox
                .folder(&project, &local[..8], preview, false)
                .shown
                .is_empty()
        );
        assert_eq!(inbox.folder(&project, &local, None, true).shown, local);
    }
}
