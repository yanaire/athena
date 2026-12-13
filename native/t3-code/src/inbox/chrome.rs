//! Keep the header and utilities outside the thread scroller. These controls
//! return responses; file dialogs, dispatches and the archive transition stay
//! with App. A badge refresh must not move focus away from search.
use super::*;
use egui::{Align, Layout, Response, Sense, Stroke, TextureId, WidgetInfo, WidgetType};

const GAP: f32 = 4.;
const ICON: f32 = 28.;
const BAR: f32 = 32.;
pub(crate) const MARGIN: egui::Margin = egui::Margin::symmetric(8, 10);
pub(crate) const FOOTER_HEIGHT: f32 = 3. + 6. + 31. + 3. + 30.;

pub(crate) struct Header {
    pub new_thread: Response,
    pub open: Response,
    pub archive: Response,
    pub search: Response,
}

pub(crate) struct Footer {
    pub settings: Response,
    pub project: Response,
    pub palette: Response,
}

fn action(ui: &mut Ui, glyph: Icon, label: &'static str, selected: bool) -> Response {
    let (_, rect) = ui.allocate_space(vec2(ICON, ICON));
    let r = ui.interact(
        rect,
        ui.make_persistent_id(("sidebar-action", label)),
        Sense::click(),
    );
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), label));
    if selected || r.hovered() {
        ui.painter().rect_filled(rect, 6, pale());
    }
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect,
            6,
            Stroke::new(1_f32, accent()),
            egui::StrokeKind::Inside,
        );
    }
    icon(
        ui,
        rect.center(),
        glyph,
        if selected || r.hovered() {
            accent()
        } else {
            text_color()
        },
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn bar<R>(ui: &mut Ui, render: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), BAR),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            ui.set_min_height(BAR);
            render(ui)
        },
    )
    .inner
}

fn can_create(shell: &Value, project: &str) -> bool {
    let mut matches = rows(shell, "projects")
        .iter()
        .filter(|p| p["id"] == project);
    !project.trim().is_empty()
        && matches
            .next()
            .is_some_and(|p| p["archivedAt"].is_null() && p["deletedAt"].is_null())
        && matches.next().is_none()
}

impl Inbox {
    pub(crate) fn sidebar_header(
        &mut self,
        ui: &mut Ui,
        logo: TextureId,
        shell: &Value,
        project: &str,
        archived: bool,
        query: &mut String,
    ) -> Header {
        ui.spacing_mut().item_spacing.y = 3.;
        let searching = !query.trim().is_empty();
        let archive = bar(ui, |ui| {
            ui.add(egui::Image::new((logo, vec2(23., 23.))).corner_radius(6));
            let filtering = !archived && !searching;
            let now = clock();
            let count = if filtering {
                rows(shell, "threads")
                    .iter()
                    .filter(|t| listed(t) && self.pending(t) && !awareness::snoozed(t, now))
                    .count()
            } else {
                0
            };
            let title = if archived {
                "보관된 대화".into()
            } else if searching {
                "검색 결과".into()
            } else if self.filtered() {
                self.filter_label()
            } else {
                "Code · Rust".into()
            };
            let controls = 1 + usize::from(filtering) + usize::from(count > 0);
            let width = (ui.available_width() - (ICON + GAP) * controls as f32).max(1.);
            ui.add_sized(
                vec2(width, BAR),
                egui::Label::new(RichText::new(&title).size(14.).strong())
                    .truncate()
                    .halign(Align::Min),
            )
            .on_hover_text(title);
            if filtering {
                if count > 0 {
                    let (_, rect) = ui.allocate_space(vec2(ICON, ICON));
                    let r = ui.interact(
                        rect,
                        ui.make_persistent_id("sidebar-requests"),
                        Sense::click(),
                    );
                    let label = format!("응답이 필요한 대화 {count}개");
                    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), &label));
                    ui.painter().rect_filled(rect.shrink(2.), 6, pale());
                    if r.has_focus() || r.hovered() {
                        ui.painter().rect_stroke(
                            rect,
                            6,
                            Stroke::new(1_f32, accent()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        count.to_string(),
                        egui::FontId::proportional(if count < 1000 { 12. } else { 9. }),
                        accent(),
                    );
                    if r.on_hover_text(label)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.view = View::Requests;
                        self.filter.clear();
                    }
                }
                let menu = action(ui, Icon::More, "대화 필터", self.filtered())
                    .on_hover_text(format!("대화 필터 · {}", self.filter_label()));
                egui::Popup::menu(&menu).show(|ui| self.filter_menu(ui, shell));
            }
            action(ui, Icon::Archive, "보관함", archived).on_hover_text(if archived {
                "대화 목록으로 돌아가기"
            } else {
                "보관함"
            })
        });

        // 10 + 32 + 3 + 15 = 60 pt: start of the search row.
        ui.add_space(15.);
        let (search, open, new_thread) = bar(ui, |ui| {
            let width = (ui.available_width() - 2. * (ICON + GAP)).max(1.);
            let (mut search, clear) = ui
                .allocate_ui_with_layout(
                    vec2(width, BAR),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                        icon(ui, rect.center(), Icon::Search, muted());
                        let trailing = if query.is_empty() { 0. } else { ICON + GAP };
                        let r = ui.add(
                            egui::TextEdit::singleline(query)
                                .id_salt("sidebar-search")
                                .margin(egui::Margin::ZERO)
                                .hint_text("대화 검색")
                                .desired_width((ui.available_width() - trailing).max(1.))
                                .frame(false),
                        );
                        let clear = trailing > 0.
                            && action(ui, Icon::Close, "검색 지우기", false)
                                .on_hover_text("검색 지우기")
                                .clicked();
                        (r, clear)
                    },
                )
                .inner;
            if clear {
                query.clear();
                search.mark_changed();
                search.request_focus();
            }
            let open =
                action(ui, Icon::Folder, "프로젝트 열기", false).on_hover_text("프로젝트 열기  ⌘O");
            // Do not dispatch to a different project if selection changes
            // between pressing and releasing the button.
            let new_thread = ui
                .push_id(("sidebar-create", project), |ui| {
                    ui.add_enabled(can_create(shell, project), |ui: &mut Ui| {
                        action(ui, Icon::Plus, "새 대화", false)
                    })
                })
                .inner
                .on_hover_text("새 대화  ⌘N")
                .on_disabled_hover_text("먼저 프로젝트를 선택하세요.");
            (search, open, new_thread)
        });
        ui.add_space(7.);
        Header {
            new_thread,
            open,
            archive,
            search,
        }
    }
}

pub(crate) fn footer(ui: &mut Ui, forge_nav: impl FnOnce(&mut Ui)) -> Footer {
    ui.add_space(6.);
    forge_nav(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let (rect, _) = ui.allocate_exact_size(vec2(11., 16.), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, success());
        let settings = ui
            .add(egui::Button::new("설정").frame(false))
            .on_hover_text("⌘,");
        let project = ui.add(egui::Button::new("프로젝트").frame(false));
        let palette = ui
            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                action(ui, Icon::Search, "명령 팔레트", false).on_hover_text("명령 팔레트   ⌘K")
            })
            .inner;
        Footer {
            settings,
            project,
            palette,
        }
    })
    .inner
}

#[cfg(test)]
mod tests;
