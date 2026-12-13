//! The main grouped list previews six active threads per folder.
//! It never derives extra rows from the selection or persists disclosure state.
use super::{App, Inbox, chrome::labels, is_ko, row_release_is_valid, s, tr};
use crate::theme::{hover_fill, muted, text_color};
use egui::{Id, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use serde_json::Value;
use t3_server::awareness;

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
}

impl App {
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
                let keep = if awareness::snoozed(row, mode.now)
                    || awareness::settled(row)
                    || !row["pinnedAt"].is_null()
                {
                    !collapsed
                } else {
                    active += 1;
                    !collapsed && active <= PREVIEW
                        || mode.current == Some(Id::new((pid, s(row, "id"))))
                };
                if !keep {
                    hidden += 1;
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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
