use super::*;
use egui::{
    Context, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape,
};

#[derive(Default)]
struct Driver {
    ctx: Context,
    inbox: Inbox,
    shell: Value,
    project: String,
    query: String,
    archived: bool,
    grouped: bool,
    width: f32,
    height: f32,
    first: Option<Rect>,
    controls: Option<Header>,
    utilities: Option<Footer>,
    hits: Vec<&'static str>,
}

impl Driver {
    fn new() -> Self {
        crate::locale::activate(crate::locale::Language::Korean);
        let mut d = Self {
            width: 204.,
            height: 460.,
            project: "current".into(),
            shell: json!({
                "projects":[{"id":"current","title":"개발"}],
                "threads":[{"id":"t","projectId":"current","title":"오프라인 예시","runningSubagentCount":3,
                    "pendingRuntimeRequest":{"kind":"approval"},"tags":["긴 태그"]}]
            }),
            ..Default::default()
        };
        apply(&d.ctx, false, [61, 91, 203]);
        d.frame(vec![]);
        d
    }

    fn header(&self) -> &Header {
        self.controls.as_ref().unwrap()
    }
    fn footer(&self) -> &Footer {
        self.utilities.as_ref().unwrap()
    }

    // Exercise the actual controls with inert replacements for App actions,
    // the 31 pt project header, and the 31 pt forge toolbar.
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., self.height))),
                events,
                ..Default::default()
            },
            |ctx| {
                let panel = egui::SidePanel::left("threads")
                    .exact_width(self.width)
                    .frame(egui::Frame::new().fill(side()).inner_margin(MARGIN))
                    .show(ctx, |ui| {
                        let controls = self.inbox.sidebar_header(
                            ui,
                            TextureId::default(),
                            &self.shell,
                            &self.project,
                            ListMode {
                                archived: self.archived,
                                grouped: self.grouped,
                            },
                            &mut self.query,
                        );
                        if controls.archive.clicked() {
                            self.archived = !self.archived;
                            self.query.clear();
                            self.hits.push("archive");
                        }
                        if controls.new_thread.clicked() {
                            self.hits.push("new");
                        }
                        if controls.open.clicked() {
                            self.hits.push("open");
                        }
                        if controls.search.changed() {
                            self.hits.push("search");
                        }
                        self.controls = Some(controls);
                        self.first = None;
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - FOOTER_HEIGHT).max(50.))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.grouped {
                                    ui.allocate_space(vec2(ui.available_width(), 31.));
                                }
                                for t in rows(&self.shell, "threads") {
                                    let r = self.inbox.row(ui, t, true);
                                    self.first.get_or_insert(r.rect);
                                }
                            });
                        self.inbox.settled_bar(
                            ui,
                            &self.shell,
                            !self.archived && self.query.trim().is_empty(),
                        );
                        self.utilities = Some(footer(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.;
                                let _ = button(ui, Icon::Issue, "이슈", false);
                                let _ = button(ui, Icon::Pull, "PR", false);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let _ = button(ui, Icon::Clone, "", false);
                                });
                            });
                        }));
                        let f = self.utilities.as_ref().unwrap();
                        if f.palette.clicked() {
                            self.hits.push("palette");
                        } else if f.project.clicked() {
                            self.hits.push("project");
                        } else if f.settings.clicked() {
                            self.hits.push("settings");
                        }
                    });
                assert_eq!(panel.response.rect.width(), self.width);
            },
        )
    }

    fn pointer(&mut self, pos: Pos2, pressed: bool) -> FullOutput {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ])
    }
    fn click(&mut self, pos: Pos2) -> FullOutput {
        self.pointer(pos, true);
        self.pointer(pos, false)
    }

    fn key(&mut self, key: Key) -> FullOutput {
        let key = |pressed| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]
        };
        let out = self.frame(key(true));
        self.frame(key(false));
        out
    }
}

fn named(out: &FullOutput, label: &str) -> bool {
    out.platform_output
        .events
        .iter()
        .any(|event| event.widget_info().label.as_deref() == Some(label))
}

#[test]
fn first_row_and_fixed_tools_fit_even_at_minimum_width_and_low_height() {
    let mut d = Driver::new();
    for grouped in [false, true] {
        d.grouped = grouped;
        for (w, h) in [(204., 460.), (244., 560.), (360., 880.)] {
            d.width = w;
            d.height = h;
            for query in ["", "한국어와 영어로 매우 긴 검색어를 입력합니다."] {
                d.query = query.into();
                d.frame(vec![]);
                let head = d.header();
                let foot = d.footer();
                let first = d.first.unwrap();
                assert_eq!(first.top(), if grouped { 136. } else { 102. });
                assert!(head.search.rect.right() < head.open.rect.left());
                assert!(head.open.rect.right() <= head.new_thread.rect.left());
                assert!(head.new_thread.rect.bottom() < first.top());
                assert!(foot.settings.rect.right() < foot.project.rect.left());
                assert!(foot.project.rect.right() < foot.palette.rect.left());
                for r in [
                    &head.open,
                    &head.archive,
                    &head.new_thread,
                    &head.search,
                    &foot.project,
                    &foot.settings,
                    &foot.palette,
                ] {
                    assert!(
                        r.rect.left() >= 0. && r.rect.right() <= w && r.rect.bottom() <= h,
                        "{:?}",
                        r.rect
                    );
                    assert_eq!(r.rect, r.interact_rect);
                }
            }
        }
    }
}

#[test]
fn search_clear_archive_and_filters_stay_independent_when_keyboard_focus_moves() {
    let mut d = Driver::new();
    let archive = d.header().archive.rect.center();
    let count = archive - vec2(2. * (ICON + GAP), 0.);
    assert!(named(&d.click(count), "응답이 필요한 대화 1개"));
    assert!(d.inbox.view == View::Requests);
    let search = d.header().search.id;
    d.click(d.header().search.rect.center());
    d.frame(vec![Event::Text("검토".into())]);
    d.frame(vec![]);
    assert_eq!(d.query, "검토");
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(search));
    assert_eq!(d.header().archive.rect.center(), archive);
    let clear = d.header().open.rect.center() - vec2(ICON + 12., 0.);
    assert!(named(&d.click(clear), "검색 지우기"));
    assert!(d.query.is_empty());
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(search));
    d.frame(vec![Event::Text("다시".into())]);
    assert!(named(&d.click(archive), "보관함"));
    assert!(d.archived && d.query.is_empty());
    let out = d.frame(vec![]);
    assert!(
        out.shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()=="보관된 대화"))
    );
    d.click(archive);
    assert!(!d.archived && d.inbox.view == View::Requests);
    assert_eq!(d.hits, ["search", "search", "search", "archive", "archive"]);
}

#[test]
fn missing_deleted_and_ambiguous_projects_do_not_launch_or_disable_open() {
    let mut d = Driver::new();
    for list in [
        json!([]),
        json!([{"id":"other"}]),
        json!([{"id":"current","deletedAt":"now"}]),
        json!([{"id":"current","archivedAt":"now"}]),
        json!([{"id":"current"},{"id":"current"}]),
    ] {
        d.shell["projects"] = list;
        d.frame(vec![]);
        assert!(!d.header().new_thread.enabled() && d.header().open.enabled());
        d.click(d.header().new_thread.rect.center());
        assert!(d.hits.is_empty());
    }
    d.project.clear();
    d.frame(vec![]);
    assert!(!d.header().new_thread.enabled());
    let out = d.click(d.header().open.rect.center());
    assert!(named(&out, "프로젝트 열기"));
    assert_eq!(d.hits, ["open"]);
}

#[test]
fn click_and_tab_enter_reach_the_same_new_thread_and_utility_targets() {
    let mut d = Driver::new();
    let open = d.header().open.id;
    d.ctx.memory_mut(|m| m.request_focus(open));
    d.key(Key::Tab);
    let button = d.header().new_thread.id;
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(button));
    assert!(named(&d.key(Key::Enter), "새 대화"));
    let target = d.ctx.read_response(button).unwrap().interact_rect.center();
    assert!(named(&d.click(target), "새 대화"));
    d.click(d.footer().settings.rect.center());
    d.click(d.footer().project.rect.center());
    let out = d.click(d.footer().palette.rect.center());
    assert!(named(&out, "명령 팔레트"));
    assert_eq!(d.hits, ["new", "new", "settings", "project", "palette"]);
}

#[test]
fn press_and_release_must_belong_to_the_same_project() {
    let mut d = Driver::new();
    d.shell["projects"] = json!([{"id":"current"},{"id":"second"}]);
    let new = d.header().new_thread.rect.center();
    d.pointer(new, true);
    d.project = "second".into();
    d.pointer(new, false);
    assert!(d.hits.is_empty());
    assert!(named(&d.click(new), "새 대화"));
    assert_eq!(d.hits, ["new"]);
}

#[test]
fn popup_tag_filter_survives_an_archive_round_trip() {
    let mut d = Driver::new();
    let archive = d.header().archive.rect.center();
    let menu = archive - vec2(ICON + GAP, 0.);
    assert!(named(&d.click(menu), "대화 필터"));
    d.frame(vec![]);
    let out = d.frame(vec![]);
    let tag = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == "긴 태그" => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap();
    d.click(tag);
    assert_eq!(d.inbox.filter, "긴 태그");
    d.click(archive);
    assert!(d.archived);
    d.click(archive);
    assert!(!d.archived);
    assert_eq!(d.inbox.filter, "긴 태그");
    assert_eq!(d.hits, ["archive", "archive"]);
}

#[test]
fn chrome_matches_256pt_rail_and_does_not_navigate_on_its_own() {
    let mut d = Driver::new();
    d.width = 256.;
    d.height = 656.;
    d.frame(vec![]);
    assert!(d.hits.is_empty());
    assert_eq!(d.header().collapse.rect.center(), egui::pos2(24., 26.));
    assert_eq!(d.header().open.rect.center(), egui::pos2(205., 76.));
    assert_eq!(d.header().new_thread.rect.center(), egui::pos2(233., 76.));
    assert_eq!(d.header().search.rect.left(), 40.);
    assert_eq!(d.header().search.rect.right(), 179.);
    assert_eq!(d.footer().settings.rect.center(), egui::pos2(24., 632.));
    assert_eq!(d.footer().usage.rect.center(), egui::pos2(96., 632.));
    assert!(named(&d.click(egui::pos2(24., 26.)), "사이드바 접기"));
    assert!(named(&d.click(egui::pos2(96., 632.)), "사용량"));
    assert!(named(&d.click(egui::pos2(60., 632.)), "이슈 · PR · 저장소"));
    d.frame(vec![]);
    let out = d.frame(vec![]);
    for label in ["이슈", "PR"] {
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==label))
        );
    }
    d.key(Key::Escape);
    d.frame(vec![]);
    d.click(egui::pos2(36., 588.));
    assert!(d.inbox.view == View::Settled);
    d.click(egui::pos2(36., 588.));
    assert!(d.inbox.view == View::All);
    d.query = "검색 중".into();
    d.frame(vec![]);
    d.click(egui::pos2(36., 588.));
    assert!(d.inbox.view == View::All);
}

#[test]
fn width_uses_the_main_content_floor_and_single_group_can_still_fold() {
    for (w, expected) in [
        (768., 208.),
        (820., 208.),
        (864., 224.),
        (900., 256.),
        (1024., 256.),
        (1440., 256.),
    ] {
        let range = width_range(w);
        assert_eq!(256_f32.clamp(*range.start(), *range.end()), expected);
    }
    let mut d = Driver::new();
    d.grouped = true;
    d.frame(vec![]);
    for (name, collapsed) in [("프로젝트 접기", true), ("프로젝트 펼치기", false)] {
        let menu = d.header().archive.rect.center() - vec2(ICON + GAP, 0.);
        d.click(menu);
        d.frame(vec![]);
        let out = d.frame(vec![]);
        let pt = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == name => Some(t.pos + t.galley.size() / 2.),
                _ => None,
            })
            .unwrap();
        d.click(pt);
        assert_eq!(d.inbox.collapsed.contains("current"), collapsed);
        d.frame(vec![]);
    }
    assert!(d.hits.is_empty());
}

#[test]
fn locale_keeps_toolbar_focus_filters_search_and_pending_actions() {
    use crate::locale::{Language, activate};
    let mut d = Driver::new();
    let create = d.header().new_thread.id;
    d.ctx.memory_mut(|m| m.request_focus(create));
    activate(Language::English);
    let out = d.frame(vec![]);
    for label in ["Search", "Settled", "오프라인 예시"] {
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==label)),
            "{label}"
        );
    }
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(create));
    assert!(named(&d.key(Key::Enter), "New thread"));
    let pending = d.header().archive.rect.center() - vec2(2. * (ICON + GAP), 0.);
    assert!(named(&d.click(pending), "1 thread needs a response"));
    assert_eq!(d.inbox.filter_label(), "Needs a response");
    activate(Language::Korean);
    d.frame(vec![]);
    assert_eq!(d.inbox.filter_label(), "응답 필요");
    d.query = "Search 검색".into();
    let search = d.header().search.id;
    d.ctx.memory_mut(|m| m.request_focus(search));
    activate(Language::English);
    d.frame(vec![]);
    assert_eq!(d.ctx.memory(|m| m.focused()), Some(search));
    assert_eq!(d.query, "Search 검색");
    assert!(named(&d.click(d.header().archive.rect.center()), "Archive"));
    assert_eq!(d.hits, ["new", "archive"]);
}

#[test]
fn inter_brand_and_small_labels_leave_sidebar_buttons_and_typed_search_unchanged() {
    let mut d = Driver::new();
    crate::locale::activate(crate::locale::Language::English);
    d.width = 256.;
    let bounds = |d: &Driver| {
        let h = d.header();
        let f = d.footer();
        [
            &h.collapse,
            &h.archive,
            &h.search,
            &h.open,
            &h.new_thread,
            &f.settings,
            &f.project,
            &f.palette,
        ]
        .map(|r| (r.id, r.rect, r.interact_rect))
    };
    d.frame(vec![]);
    let expected = bounds(&d);
    let mut fonts = egui::FontDefinitions::default();
    heading::install(&mut fonts);
    d.ctx.set_fonts(fonts);
    let out = d.frame(vec![]);
    assert_eq!(bounds(&d), expected);
    for (label, size) in [("Athena", 14.), ("Search", 14.), ("Settled", 12.)] {
        let painted = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t),
                _ => None,
            })
            .unwrap();
        let f = &painted.galley.job.sections[0].format;
        assert!(
            matches!(f.font_id.family, egui::FontFamily::Name(_)),
            "{label}"
        );
        assert_eq!(f.font_id.size, size);
        assert!(!painted.galley.elided);
        if label == "Athena" {
            assert!((painted.galley.size().x - 44.906).abs() < 1.);
        }
    }
    d.header().search.request_focus();
    let out = d.frame(vec![Event::Text("혼합 Query".into())]);
    assert_eq!(d.query, "혼합 Query");
    assert!(out.shapes.iter().any(|s| matches!(&s.shape,
        Shape::Text(t) if t.galley.text()==d.query
        && t.galley.job.sections[0].format.font_id.family == egui::FontFamily::Proportional)));
}
