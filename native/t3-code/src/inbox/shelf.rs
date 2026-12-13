//! A local projection over the same live rows as the sidebar. Opening the
//! shelf never changes a filter, fetches a page, or performs a thread action.
use super::{
    App, Inbox, activity, chrome::labels, folder, navigation, row_release_is_valid, rows, s, tr,
};
use crate::theme::{hover_fill, muted, text_color};
use egui::{Id, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use serde_json::Value;
use std::cmp::Reverse;
use t3_server::awareness;

const FIRST: usize = 10;
const PAGE: usize = 25;

#[derive(Clone, Copy)]
pub(super) struct Disclosure {
    owner: Id,
    open: bool,
    limit: usize,
}

pub(crate) struct Shelf<'a> {
    state: Disclosure,
    rows: Vec<&'a Value>,
    current: Option<&'a Value>,
    scroll_to: Option<&'a str>,
}

impl Inbox {
    pub(crate) fn take_settled<'a>(
        &self,
        visible: &mut Vec<&'a Value>,
        shell: &Value,
        env: &str,
        preview: Option<folder::Preview>,
    ) -> Option<Shelf<'a>> {
        let scope = preview?;
        let owner = rows(shell, "projects").iter().fold(scope.owner, |id, p| {
            id.with((s(p, "id"), s(p, "workspaceRoot"), s(p, "createdAt")))
        });
        let state = self
            .settled
            .filter(|d| d.owner == owner)
            .unwrap_or(Disclosure {
                owner,
                open: false,
                limit: FIRST,
            });
        let rows = navigation::take_scoped(visible, shell, env, |t| {
            awareness::settled(t)
                && !self.pending(t)
                && !awareness::snoozed(t, scope.now)
                && !navigation::leaving(t)
        });
        let current = scope.current.and_then(|id| {
            rows.iter()
                .copied()
                .find(|t| Id::new((s(t, "projectId"), s(t, "id"))) == id)
        });
        let mut shelf = Shelf {
            state,
            rows,
            current,
            scroll_to: None,
        };
        if state.open {
            shelf.sort();
        }
        Some(shelf)
    }
}

impl<'a> Shelf<'a> {
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn sort(&mut self) {
        self.rows.sort_by_cached_key(|&row| {
            let at = awareness::time(row, "settledAt")
                .or_else(|| activity::timestamp(row))
                .unwrap_or_default();
            (Reverse(at), s(row, "id"))
        });
    }

    pub(super) fn shown(&self) -> impl Iterator<Item = &'a Value> + '_ {
        let n = if self.state.open {
            self.state.limit.min(self.rows.len())
        } else {
            0
        };
        let current = self
            .current
            .filter(|t| !self.rows[..n].iter().any(|row| std::ptr::eq(*row, *t)));
        self.rows[..n].iter().copied().chain(current)
    }

    pub(crate) fn first_for(&self, project: &str) -> Option<&'a str> {
        self.rows
            .iter()
            .copied()
            .find(|t| t["projectId"] == project)
            .map(|t| s(t, "id"))
    }

    pub(crate) fn reveal(&mut self, project: &str) {
        if !self.state.open {
            self.sort();
        }
        if let Some(i) = self.rows.iter().position(|t| t["projectId"] == project) {
            self.state.open = true;
            self.state.limit = self
                .state
                .limit
                .max(FIRST + (i + 1).saturating_sub(FIRST).div_ceil(PAGE) * PAGE);
            self.scroll_to = Some(s(self.rows[i], "id"));
        }
    }

    fn more(&self) -> usize {
        if self.state.open {
            PAGE.min(self.rows.len().saturating_sub(self.shown().count()))
        } else {
            0
        }
    }

    fn header(&self, ui: &mut Ui) -> egui::Response {
        let open = self.state.open;
        let count = self.rows.len();
        let label = tr("Settled", "정리됨");
        let gap = ui.spacing().item_spacing.y;
        let buttons = if self.more() > 0 { 36. + gap } else { 0. };
        let rows = self.shown().count() as f32 * (34. + gap);
        // Like the fork's mt-auto: anchor a short list just above the footer.
        ui.add_space((ui.available_height() - 32. - buttons - rows).max(0.));
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 32.));
        let r = ui.interact(
            rect,
            ui.make_persistent_id(("sidebar-settled-shelf", self.state.owner)),
            Sense::click(),
        );
        r.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::SelectableLabel,
                r.enabled(),
                open,
                format!("{label} · {count}"),
            )
        });
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            let color = if r.hovered() || r.has_focus() {
                p.rect_filled(rect, 6, hover_fill());
                text_color()
            } else {
                muted()
            };
            let mut area = rect.shrink2(vec2(10., 0.));
            area.max.x -= 20.;
            area.max.x = labels::line(
                p,
                area,
                &count.to_string(),
                labels::Face::Small(false),
                color,
                true,
            ) - 6.;
            labels::line(p, area, label, labels::Face::Small(true), color, false);
            let center = rect.right_center() - vec2(16., 0.);
            for d in [-3., 3.] {
                let (a, b) = if open {
                    (vec2(d, -1.5), vec2(0., 1.5))
                } else {
                    (vec2(-1.5, d), vec2(1.5, 0.))
                };
                p.line_segment([center + a, center + b], Stroke::new(1.5_f32, color));
            }
        }
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

impl App {
    pub(crate) fn show_settled(&mut self, ui: &mut Ui, shelf: Option<Shelf<'_>>) {
        let Some(mut list) = shelf else { return };
        // The closed header may be bottom-aligned. After expansion the gap
        // shrinks, so anchor to the end of the active list, not its old rect.
        let start = ui.cursor().min;
        let header = list.header(ui);
        if header.clicked() && row_release_is_valid(&header) {
            list.state.open = !list.state.open;
            if list.state.open {
                list.sort();
                if !list.rows.is_empty() {
                    ui.scroll_to_rect(
                        egui::Rect::from_min_size(start, vec2(1., 32.)),
                        Some(egui::Align::Min),
                    );
                }
            }
        }
        for t in list.shown() {
            // A press on a regular card must not become a shelf click if
            // settlement, scope or the active checkout changes mid-gesture.
            let id = ("settled-thread", list.state.owner, s(t, "id"));
            let r = ui.push_id(id, |ui| self.list_row(ui, t, true)).response;
            if list.scroll_to.is_some_and(|id| t["id"] == id) {
                r.scroll_to_me(None);
            }
        }
        let more = list.more();
        if more > 0
            && folder::reveal(
                ui,
                ui.make_persistent_id(("sidebar-settled-more", list.state.owner, list.state.limit)),
                false,
                more,
            )
        {
            list.state.limit = list.state.limit.saturating_add(PAGE);
        }
        self.inbox.settled = Some(list.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settled_pages_keep_the_current_tail_without_spending_an_extra_slot() {
        let rows = (0..39)
            .map(|i| {
                let at = format!("2025-01-01T00:00:{i:02}Z");
                json!({"id": format!("t{i}"), "projectId": "p", "settledAt": at})
            })
            .collect::<Vec<_>>();
        let mut list = Shelf {
            state: Disclosure {
                owner: Id::NULL,
                open: false,
                limit: FIRST,
            },
            rows: rows.iter().collect(),
            current: Some(&rows[1]),
            scroll_to: None,
        };
        assert_eq!(list.shown().collect::<Vec<_>>(), [&rows[1]]);
        list.state.open = true;
        list.sort();
        assert_eq!(list.shown().next(), Some(&rows[38]));
        assert_eq!(list.shown().last(), Some(&rows[1]));
        assert_eq!(list.shown().count(), 11);
        assert_eq!(list.more(), 25);
        list.state.limit += PAGE;
        assert_eq!(list.more(), 3);
        list.state.limit += PAGE;
        assert_eq!(list.shown().count(), 39);
        assert_eq!(list.more(), 0);
    }
}
