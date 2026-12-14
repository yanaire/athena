//! Sidebar and workspace chrome return widget responses, not commands.
//! Keep reads, opening folders, thread selection and panel visits in App.
use super::*;
use egui::{
    Align, Align2, FontId, Layout, Rect, Response, Sense, Stroke, TextureId, WidgetInfo, WidgetType,
};

pub(crate) mod details;
pub(super) mod labels;
pub(crate) mod paint;
mod workspace;
use paint::{Glyph, glyph};
pub(crate) use workspace::{WORKSPACE_MARGIN, Workspace};

const GAP: f32 = 4.;
const ICON: f32 = 28.;
const BAR: f32 = 32.;
pub(crate) const MARGIN: egui::Margin = egui::Margin {
    left: 8,
    right: 9,
    top: 10,
    bottom: 8,
};
pub(crate) const FOOTER_HEIGHT: f32 = 3. + 32. + 12. + 32.;

// v0.1.15 threadSidebarWidth.ts: reserve 40rem for the main workspace.
pub(crate) fn width_range(viewport: f32) -> std::ops::RangeInclusive<f32> {
    208.0..=(viewport.floor() - 640.).max(208.)
}

pub(crate) struct ListMode {
    pub archived: bool,
    pub grouped: bool,
}

pub(crate) struct Header {
    pub new_thread: Response,
    pub open: Response,
    pub archive: Response,
    pub search: Response,
    pub collapse: Response,
}

pub(crate) struct Footer {
    pub settings: Response,
    pub project: Response,
    pub palette: Response,
    pub usage: Response,
}

// Localized copy must not be part of a control's identity: Tab focus
// and an open popup should survive a language change.
fn control(ui: &mut Ui, size: f32, key: impl std::hash::Hash, label: &str) -> Response {
    let (_, rect) = ui.allocate_space(vec2(size, size));
    let r = ui.interact(
        rect,
        ui.make_persistent_id(("chrome-action", key)),
        Sense::click(),
    );
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, r.enabled(), label));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn decorate(ui: &Ui, r: &Response, ic: Glyph, selected: bool, on_blue: bool) {
    let fill = if on_blue {
        Color32::from_white_alpha(45)
    } else if selected {
        pale()
    } else {
        hover_fill()
    };
    if selected || r.hovered() {
        ui.painter().rect_filled(r.rect, 6, fill);
    }
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect,
            6,
            Stroke::new(1_f32, if on_blue { Color32::WHITE } else { accent() }),
            egui::StrokeKind::Inside,
        );
    }
    let color = if on_blue {
        Color32::from_white_alpha(230)
    } else if selected {
        accent()
    } else if r.hovered() {
        ink()
    } else if matches!(ic, Glyph::Details | Glyph::Bottom | Glyph::Right) {
        text_color()
    } else if matches!(
        ic,
        Glyph::Gear | Glyph::Pull | Glyph::Usage | Glyph::Folder | Glyph::Compose
    ) {
        muted().gamma_multiply(0.8)
    } else {
        muted()
    };
    glyph(ui, r.rect.center(), ic, color);
}

fn action(ui: &mut Ui, ic: Glyph, key: &'static str, label: &'static str) -> Response {
    let r = control(ui, ICON, key, label);
    decorate(ui, &r, ic, false, false);
    r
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
        mode: ListMode,
        query: &mut String,
    ) -> Header {
        let ListMode { archived, grouped } = mode;
        ui.spacing_mut().item_spacing.y = 3.;
        let searching = !self.sidebar_query(archived, query).is_empty();
        paint::backdrop(ui);
        let (collapse, archive) = bar(ui, |ui| {
            let hover = ui.rect_contains_pointer(ui.max_rect());
            let collapse = control(ui, BAR, "hide-sidebar", tr("Hide sidebar", "사이드바 접기"));
            decorate(ui, &collapse, Glyph::Hide, false, true);
            let collapse = collapse.on_hover_text(tr("Hide sidebar", "사이드바 접기"));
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
                tr("Archived threads", "보관된 대화").into()
            } else if searching {
                tr("Search results", "검색 결과").into()
            } else if self.filtered() {
                self.filter_label()
            } else {
                "Athena".into()
            };
            let controls = 1 + usize::from(filtering) + usize::from(count > 0);
            let width = (ui.available_width() - (ICON + GAP) * controls as f32).max(1.);
            let (rect, brand) = ui.allocate_exact_size(vec2(width, BAR), Sense::hover());
            let p = ui.painter().with_clip_rect(rect);
            // The fork uses its own 20pt mark before the home wordmark.
            // Search/archive and active filter titles keep the full lane.
            let home = filtering && !self.filtered();
            let color = if home {
                Color32::from_white_alpha(179)
            } else {
                Color32::WHITE
            };
            let name = if home {
                p.layout_job(labels::Face::Brand.job(&p, &title, color))
            } else {
                p.layout_no_wrap(title.clone(), FontId::proportional(15.), color)
            };
            // A waiting-count badge may leave room for the name but not
            // both marks. Drop only the image, never half the wordmark.
            let show_mark = home && width >= 30. + name.size().x;
            if show_mark {
                p.image(
                    logo,
                    Rect::from_min_size(rect.left_center() + vec2(6., -10.), vec2(20., 20.)),
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
            let offset = if show_mark {
                vec2(30., 0.)
            } else {
                vec2(5., 0.)
            };
            let pos = rect.left_center() + offset - vec2(0., name.size().y / 2.);
            p.galley(pos, name, color);
            brand.on_hover_ui(|ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new((logo, vec2(20., 20.))).corner_radius(5));
                    ui.label(format!(
                        "{title} · {}",
                        tr("Unofficial Rust fork", "비공식 Rust 포크")
                    ));
                });
            });
            if filtering {
                if count > 0 {
                    let label = if is_ko() {
                        format!("응답이 필요한 대화 {count}개")
                    } else if count == 1 {
                        "1 thread needs a response".to_owned()
                    } else {
                        format!("{count} threads need a response")
                    };
                    let r = control(ui, ICON, "requests", &label);
                    ui.painter()
                        .rect_filled(r.rect.shrink(2.), 6, Color32::from_black_alpha(82));
                    if r.has_focus() || r.hovered() {
                        ui.painter().rect_stroke(
                            r.rect,
                            6,
                            Stroke::new(1_f32, Color32::WHITE),
                            egui::StrokeKind::Inside,
                        );
                    }
                    ui.painter().text(
                        r.rect.center(),
                        Align2::CENTER_CENTER,
                        count.to_string(),
                        FontId::proportional(if count < 1000 { 12. } else { 9. }),
                        Color32::WHITE,
                    );
                    if r.on_hover_text(label).clicked() {
                        self.view = View::Requests;
                        self.filter.clear();
                    }
                }
                let menu = control(ui, ICON, "view-filter", tr("Filter threads", "대화 필터"));
                if hover || menu.has_focus() || self.filtered() {
                    decorate(
                        ui,
                        &menu,
                        Glyph::Standard(Icon::More),
                        self.filtered(),
                        true,
                    );
                }
                let menu = menu.on_hover_text(format!(
                    "{} · {}",
                    tr("Filter threads", "대화 필터"),
                    self.filter_label()
                ));
                egui::Popup::menu(&menu).show(|ui| {
                    self.filter_menu(ui, shell);
                    if grouped && let [only] = rows(shell, "projects") {
                        let id = s(only, "id");
                        if !id.trim().is_empty() {
                            let collapsed = self.collapsed.contains(id);
                            ui.separator();
                            if ui
                                .button(if collapsed {
                                    tr("Expand project", "프로젝트 펼치기")
                                } else {
                                    tr("Collapse project", "프로젝트 접기")
                                })
                                .clicked()
                            {
                                if collapsed {
                                    self.collapsed.remove(id);
                                } else {
                                    self.collapsed.insert(id.to_owned());
                                }
                                ui.close();
                            }
                        }
                    }
                });
            }
            let archive = control(ui, ICON, "archive", tr("Archive", "보관함"));
            if hover || archive.has_focus() || archived {
                decorate(ui, &archive, Glyph::Standard(Icon::Archive), archived, true);
            }
            (
                collapse,
                archive.on_hover_text(if archived {
                    tr("Back to threads", "대화 목록으로 돌아가기")
                } else {
                    tr("Archive", "보관함")
                }),
            )
        });

        ui.add_space(15.);
        let (query, search_id, hint) = if archived {
            (
                &mut self.archive_query,
                "sidebar-archive-search",
                tr("Search titles", "제목 검색"),
            )
        } else {
            (query, "sidebar-search", tr("Search", "검색"))
        };
        let (search, open, new_thread) = bar(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let width = (ui.available_width() - ICON * 2. - 12.).max(1.);
            let (mut search, clear) = ui
                .allocate_ui_with_layout(
                    vec2(width, BAR),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(32., 16.), Sense::hover());
                        glyph(
                            ui,
                            rect.center(),
                            Glyph::Search,
                            muted().gamma_multiply(0.8),
                        );
                        let trailing = if query.is_empty() { 0. } else { ICON };
                        let r = ui.add(
                            egui::TextEdit::singleline(query)
                                .id_salt(search_id)
                                .margin(egui::Margin {
                                    right: 1,
                                    ..egui::Margin::ZERO
                                })
                                .hint_text(RichText::new(hint).color(muted()).font(heading::font(
                                    ui.painter(),
                                    14.,
                                    true,
                                )))
                                .desired_width((ui.available_width() - trailing - 1.).max(1.))
                                .frame(false),
                        );
                        let clear = (trailing > 0.).then(|| {
                            action(
                                ui,
                                Glyph::Standard(Icon::Close),
                                "clear-search",
                                tr("Clear thread search", "검색 지우기"),
                            )
                            .on_hover_text(tr("Clear thread search", "검색 지우기"))
                        });
                        if searching && !archived {
                            self.reveal.search_control(&r);
                            if let Some(clear) = &clear {
                                self.reveal.search_control(clear);
                            }
                        }
                        let clear = clear.is_some_and(|button| button.clicked());
                        (r, clear)
                    },
                )
                .inner;
            if clear {
                query.clear();
                search.mark_changed();
                search.request_focus();
            }
            ui.add_space(12.);
            let open = action(
                ui,
                Glyph::Folder,
                "open-project",
                tr("Open project", "프로젝트 열기"),
            )
            .on_hover_text(tr("Open project  ⌘O", "프로젝트 열기  ⌘O"));
            let new_thread = ui
                .push_id(("sidebar-create", project), |ui| {
                    ui.add_enabled(can_create(shell, project), |ui: &mut Ui| {
                        action(
                            ui,
                            Glyph::Compose,
                            "new-thread",
                            tr("New thread", "새 대화"),
                        )
                    })
                })
                .inner
                .on_hover_text(tr("New thread  ⌘N", "새 대화  ⌘N"))
                .on_disabled_hover_text(tr(
                    "Choose a project first.",
                    "먼저 프로젝트를 선택하세요.",
                ));
            (search, open, new_thread)
        });
        if archived {
            self.archive_field = Some(search.id);
        } else if search.changed() {
            self.search = Default::default();
            self.menu.search_changed(query);
        }
        ui.add_space(7.);
        Header {
            new_thread,
            open,
            archive,
            search,
            collapse,
        }
    }

    pub(crate) fn settled_bar(&mut self, ui: &mut Ui, shell: &Value, available: bool) {
        let count = rows(shell, "threads")
            .iter()
            .filter(|t| listed(t) && awareness::settled(t) && !self.pending(t))
            .count();
        let selected = self.view == View::Settled && available;
        let label = if selected {
            tr("All threads", "모든 대화")
        } else {
            tr("Settled", "정리됨")
        };
        let r = ui.add_enabled(available, |ui: &mut Ui| {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), BAR));
            let r = ui.interact(
                rect,
                ui.make_persistent_id("sidebar-settled"),
                Sense::click(),
            );
            r.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    r.enabled(),
                    selected,
                    format!("{label} · {count}"),
                )
            });
            if r.hovered() || r.has_focus() || selected {
                ui.painter().rect_filled(rect, 6, hover_fill());
            }
            let color = if selected { ink() } else { muted() };
            let mut area = Rect::from_min_max(rect.min + vec2(10., 0.), rect.max - vec2(10., 0.));
            if available {
                area.max.x = rect.right() - 30.;
                area.max.x = labels::line(
                    ui.painter(),
                    area,
                    &count.to_string(),
                    labels::Face::Small(false),
                    color,
                    true,
                ) - 6.;
                glyph(
                    ui,
                    rect.right_center() - vec2(16., 0.),
                    Glyph::Chevron,
                    color.gamma_multiply(0.60),
                );
            }
            labels::line(
                ui.painter(),
                area,
                label,
                labels::Face::Small(true),
                color,
                false,
            );
            r
        });
        if r.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_disabled_hover_text(tr(
                "Available in the main thread list.",
                "일반 대화 목록에서 사용할 수 있습니다.",
            ))
            .clicked()
        {
            self.view = if selected { View::All } else { View::Settled };
            self.filter.clear();
        }
    }
}

pub(crate) fn footer(ui: &mut Ui, forge_nav: impl FnOnce(&mut Ui)) -> Footer {
    ui.add_space(9.);
    bar(ui, |ui| {
        let hover = ui.rect_contains_pointer(ui.max_rect());
        let settings = control(ui, BAR, "settings", tr("Settings", "설정"));
        decorate(ui, &settings, Glyph::Gear, false, false);
        let settings = settings.on_hover_text(tr("Settings", "설정"));
        let forge = control(
            ui,
            BAR,
            "forge",
            tr(
                "Issues · Pull requests · Repositories",
                "이슈 · PR · 저장소",
            ),
        );
        decorate(ui, &forge, Glyph::Pull, false, false);
        let forge = forge.on_hover_text(tr(
            "Issues · Pull requests · Repositories",
            "이슈 · PR · 저장소",
        ));
        egui::Popup::menu(&forge).show(|ui| {
            ui.set_min_width(202.);
            forge_nav(ui);
        });
        let usage = control(ui, BAR, "usage", tr("Usage", "사용량"));
        decorate(ui, &usage, Glyph::Usage, false, false);
        let usage = usage.on_hover_text(tr("Usage", "사용량"));
        ui.add_space((ui.available_width() - 2. * BAR - GAP).max(0.));
        let project = control(
            ui,
            BAR,
            "project-settings",
            tr("Project settings", "프로젝트 설정"),
        );
        let palette = control(
            ui,
            BAR,
            "command-palette",
            tr("Command palette", "명령 팔레트"),
        );
        for (r, icon_id) in [(&project, Icon::Folder), (&palette, Icon::Search)] {
            if hover || r.has_focus() {
                decorate(ui, r, Glyph::Standard(icon_id), false, false);
            }
        }
        Footer {
            settings,
            usage,
            project: project.on_hover_text(tr("Project settings", "프로젝트 설정")),
            palette: palette.on_hover_text(tr("Command palette   ⌘K", "명령 팔레트   ⌘K")),
        }
    })
}

#[cfg(test)]
mod tests;
