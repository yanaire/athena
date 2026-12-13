use super::*;
use egui::{
    Context, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Shape, pos2,
};

#[derive(Default)]
struct Driver {
    ctx: Context,
    width: f32,
    generation: u64,
    hidden: bool,
    inline: bool,
    #[cfg(feature = "athena-preview")]
    outputs: Option<egui::Id>,
    project: Value,
    thread: Value,
    config: Value,
    active: Panel,
    previous: Panel,
    bar: Option<Bar>,
    menu: bool,
    hits: Vec<Panel>,
}

impl Driver {
    fn new() -> Self {
        crate::locale::activate(crate::locale::Language::Korean);
        let mut d = Self {
            width: 1024.,
            generation: 1,
            project: json!({"id":"private-p","title":"Sample Project","workspaceRoot":"/private-root"}),
            thread: json!({"id":"private-t","title":"로컬 예시로 한 문장만 답해 주세요."}),
            config: json!({"environment":{"environmentId":"private-e"},"keybindings":[
                {"command":"diff.toggle","shortcut":{"key":"d","ctrlKey":true}},
                {"command":"diff.toggle","shortcut":{"key":"j","altKey":true}},
                {"command":"device.toggle","shortcut":{"key":"g","shiftKey":true}},
                {"command":"preview.toggle","shortcut":{"key":"k","ctrlKey":true}}
            ]}),
            ..Default::default()
        };
        apply(&d.ctx, false, [61, 91, 203]);
        d.frame(vec![]);
        d
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 460.))),
                ..Default::default()
            },
            |ctx| {
                if !self.hidden {
                    egui::SidePanel::left("rail")
                        .exact_width(256.)
                        .show(ctx, |_| {});
                }
                let panel = egui::TopBottomPanel::top("header")
                    .exact_height(52.)
                    .show_separator_line(false)
                    .frame(
                        egui::Frame::new()
                            .fill(canvas())
                            .inner_margin(WORKSPACE_MARGIN),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal_centered(|ui| {
                            let bar = Workspace {
                                project: &self.project,
                                thread: &self.thread,
                                config: &self.config,
                                generation: self.generation,
                                hidden: self.hidden,
                                panel: self.active,
                                previous: self.previous,
                                #[cfg(feature = "athena-preview")]
                                outputs: self.outputs,
                                inline: self.inline.then(|| {
                                    details::Toggle::for_thread(ctx, egui::Id::new("one-thread"))
                                }),
                            }
                            .draw(ui);
                            self.menu = false;
                            egui::Popup::menu(&bar.title).show(|ui| {
                                self.menu = true;
                                ui.label("대화 이름 변경");
                            });
                            if let Some(panel) = bar.panel {
                                self.hits.push(panel);
                            }
                            self.bar = Some(bar);
                        });
                    });
                assert_eq!(panel.response.rect.height(), 52.);
            },
        )
    }
    fn title(&self) -> &Response {
        &self.bar.as_ref().unwrap().title
    }
    fn outputs(&self) -> &Response {
        &self.bar.as_ref().unwrap().outputs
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
        let events = |pressed| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]
        };
        let out = self.frame(events(true));
        self.frame(events(false));
        out
    }
}

fn named(out: &FullOutput, label: &str) -> bool {
    out.platform_output
        .events
        .iter()
        .any(|e| e.widget_info().label.as_deref() == Some(label))
}

fn position(out: &FullOutput, label: &str) -> Pos2 {
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing visible control {label}"))
}

#[test]
fn exact_panel_targets_and_label_positions_survive_resizes_and_long_titles() {
    let mut d = Driver::new();
    let out = d.frame(vec![]);
    assert!(position(&out, "SP").distance(pos2(283., 26.)) <= 1.);
    assert!(d.title().rect.left() > 400. && d.title().rect.left() < 440.);
    for dark in [false, true] {
        apply(&d.ctx, dark, [61, 91, 203]);
        d.thread["title"] =
            json!("긴 대화 제목과 키보드로 화면을 변화시키는 동작을 점검합니다. ".repeat(8));
        d.project["title"] = json!("테스트 프로젝트 ".repeat(12));
        for (w, hidden) in [
            (1024., false),
            (720., false),
            (532., false),
            (280., true),
            (1440., true),
        ] {
            d.width = w;
            d.hidden = hidden;
            let out = d.frame(vec![]);
            assert!(d.title().rect.right() < w - 105.);
            for s in &out.shapes {
                if let Shape::Text(t) = &s.shape {
                    assert!(!t.galley.text().contains("private-"));
                    assert!(t.galley.rows.len() <= 1);
                    if t.galley.text() == d.thread["title"].as_str().unwrap() {
                        assert!(t.galley.elided);
                    }
                }
            }
            d.hits.clear();
            assert!(named(&d.click(pos2(w - 59., 26.)), "터미널"));
            assert!(named(
                &d.click(pos2(w - 27., 26.)),
                "오른쪽 패널 · 파일 열기"
            ));
            assert!(d.hits == [Panel::Terminal, Panel::Files]);
        }
    }
    assert!(named(&d.click(pos2(34., 26.)), "사이드바 열기"));
    assert!(d.bar.as_ref().unwrap().reveal);
}

#[test]
fn extra_views_use_their_real_shortcuts_and_preserve_panel_selection() {
    for (name, panel) in [
        ("파일", Panel::Files),
        ("변경 사항   Alt + J", Panel::Diff),
        ("기기   Shift + G", Panel::Device),
        ("브라우저   Ctrl + K", Panel::Browser),
    ] {
        let mut d = Driver::new();
        assert!(named(&d.click(pos2(933., 26.)), "대화 세부정보 및 도구"));
        d.frame(vec![]);
        let out = d.frame(vec![]);
        let pt = position(&out, name);
        d.click(pt);
        assert!(d.hits == [panel]);
        d.active = panel;
        d.frame(vec![]);
        d.click(pos2(997., 26.));
        assert!(d.hits == [panel, panel]);
        d.previous = panel;
        d.active = Panel::None;
        d.frame(vec![]);
        d.click(pos2(997., 26.));
        assert!(d.hits == [panel, panel, panel]);
    }
    assert!(panel_choice(Panel::None, Panel::Terminal) == Panel::Files);
    assert!(panel_choice(Panel::Terminal, Panel::Side) == Panel::Files);
}

#[test]
fn keyboard_reaches_the_title_and_all_three_controls_in_display_order() {
    let mut d = Driver::new();
    let title = d.title().id;
    d.ctx.memory_mut(|m| m.request_focus(title));
    d.key(Key::Enter);
    assert!(d.menu);
    d.key(Key::Escape);
    d.frame(vec![]);
    assert!(!d.menu);
    d.ctx.memory_mut(|m| m.request_focus(title));
    d.key(Key::Tab);
    assert!(named(&d.key(Key::Enter), "대화 세부정보 및 도구"));
    d.key(Key::Escape);
    d.frame(vec![]);
    d.ctx.memory_mut(|m| m.request_focus(title));
    d.key(Key::Tab);
    d.key(Key::Tab);
    assert!(named(&d.key(Key::Enter), "터미널"));
    d.key(Key::Tab);
    d.key(Key::Enter);
    assert!(d.hits == [Panel::Terminal, Panel::Files]);
}

#[test]
fn a_held_click_cannot_transfer_to_a_different_environment_visit_or_menu() {
    for change in 0..4 {
        for pt in [
            pos2(460., 26.),
            pos2(933., 26.),
            pos2(965., 26.),
            pos2(997., 26.),
        ] {
            let mut d = Driver::new();
            d.pointer(pt, true);
            match change {
                0 => d.generation += 1,
                1 => d.config["environment"]["environmentId"] = json!("next-env"),
                2 => d.project["id"] = json!("next-p"),
                _ => d.thread["id"] = json!("next-t"),
            }
            d.pointer(pt, false);
            d.frame(vec![]);
            assert!(!d.menu && d.hits.is_empty());
            assert!(!egui::Popup::is_any_open(&d.ctx));
        }
    }
}

#[test]
fn locale_keeps_details_open_preserves_shortcuts_and_respects_the_selected_panel() {
    use crate::locale::{Language, activate};
    let mut d = Driver::new();
    activate(Language::English);
    let title = d.title().id;
    let out = d.frame(vec![]);
    position(&out, "로컬 예시로 한 문장만 답해 주세요.");
    assert!(named(&d.click(pos2(933., 26.)), "Thread details and tools"));
    d.frame(vec![]);
    let out = d.frame(vec![]);
    for label in [
        "Files",
        "Changes   Alt + J",
        "Device   Shift + G",
        "Browser   Ctrl + K",
    ] {
        position(&out, label);
    }
    activate(Language::Korean);
    let out = d.frame(vec![]);
    let browser = position(&out, "브라우저   Ctrl + K");
    assert_eq!(d.title().id, title);
    d.click(browser);
    assert!(d.hits == [Panel::Browser]);
    d.active = Panel::Browser;
    activate(Language::English);
    d.frame(vec![]);
    assert!(named(
        &d.click(pos2(997., 26.)),
        "Close right panel · Browser"
    ));
    assert!(named(&d.click(pos2(965., 26.)), "Terminal"));
    assert!(d.hits == [Panel::Browser, Panel::Browser, Panel::Terminal]);
}

#[test]
fn switching_inline_mode_during_a_press_cannot_open_the_adjacent_tool() {
    use crate::locale::{Language, activate};
    let mut d = Driver::new();
    activate(Language::English);
    d.inline = true;
    d.frame(vec![]);
    d.click(pos2(933., 26.));
    d.frame(vec![]);
    let out = d.frame(vec![]);
    position(&out, "Hide thread details");
    let files = position(&out, "Files");
    d.pointer(files, true);
    d.inline = false;
    d.frame(vec![]);
    d.pointer(files, false);
    assert!(d.hits.is_empty());
}

#[test]
fn outputs_reserve_a_compact_slot_without_moving_the_window_controls() {
    use crate::locale::{Language, activate};
    let mut d = Driver::new();
    d.thread["title"] = json!("동일 이름 ".repeat(90));
    d.project["title"] = json!("Project · ".repeat(32));
    for (language, title) in [(Language::English, "Outputs"), (Language::Korean, "결과물")] {
        activate(language);
        for dark in [false, true] {
            apply(&d.ctx, dark, [61, 91, 203]);
            for (w, hidden) in [
                (1440., false),
                (1024., false),
                (1023., false),
                (720., false),
                (532., false),
                (280., true),
            ] {
                d.width = w;
                d.hidden = hidden;
                let out = d.frame(vec![]);
                let rect = d.outputs().rect;
                assert_eq!(rect.height(), 28.);
                assert_eq!(rect.center().y, 26.);
                assert_eq!(rect.right(), w - 116.);
                assert!(rect.left() > d.title().rect.right());
                assert_eq!(
                    out.shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==title)),
                    w >= 1024.
                );
                if w >= 1024. {
                    assert!(rect.contains(position(&out, title)));
                } else {
                    assert_eq!(rect.width(), 28.);
                }
                assert!(!d.outputs().enabled());
                assert!(
                    out.shapes
                        .iter()
                        .any(|s| matches!(&s.shape,Shape::Path(path)
                    if path.points.len()>=8 && path.points.iter().all(|p| rect.contains(*p))))
                );
                assert!(out.shapes.iter().all(
                    |s| !matches!(&s.shape,Shape::Text(t) if t.galley.text().contains("private-"))
                ));
            }
        }
    }
}

#[test]
fn disconnected_or_unavailable_outputs_have_an_explanation_and_cannot_toggle() {
    use crate::locale::{Language, activate};
    for (language, note) in [
        (
            Language::English,
            if cfg!(feature = "athena-preview") {
                "Sample preview unavailable"
            } else {
                "Research engine disconnected"
            },
        ),
        (
            Language::Korean,
            if cfg!(feature = "athena-preview") {
                "예시 미리보기를 사용할 수 없습니다"
            } else {
                "연구 엔진 연결 안 됨"
            },
        ),
    ] {
        let mut d = Driver::new();
        d.ctx
            .style_mut(|style| style.interaction.tooltip_delay = 0.);
        activate(language);
        d.frame(vec![Event::PointerGone]);
        let pt = d.outputs().rect.center();
        assert!(!d.outputs().enabled());
        d.frame(vec![Event::PointerMoved(pt)]);
        for _ in 0..6 {
            d.frame(vec![]);
        }
        let out = d.frame(vec![]);
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(note))),
            "missing {note}"
        );
        d.click(pt);
        assert!(d.hits.is_empty() && !d.menu);
        d.title().request_focus();
        d.key(Key::Tab);
        assert!(!d.outputs().has_focus());
    }
}

#[cfg(feature = "athena-preview")]
mod sample {
    use super::*;
    use crate::locale::{Language, activate};
    use egui::Id;

    fn ready() -> Driver {
        let mut d = Driver::new();
        activate(Language::English);
        d.thread["projectId"] = d.project["id"].clone();
        d.outputs = Some(Id::new("sample-visit"));
        d.frame(vec![]);
        d
    }

    #[test]
    fn preview_reaches_a_sample_by_pointer_and_keyboard_and_reports_pressed_state() {
        let mut d = ready();
        let p = d.outputs().rect.center();
        assert!(d.outputs().enabled());
        let out = d.click(p);
        assert!(d.hits == [Panel::AthenaPreview]);
        assert!(out.platform_output.events.iter().any(|e| {
            let info = e.widget_info();
            info.selected == Some(false)
                && info
                    .label
                    .as_deref()
                    .is_some_and(|v| v.contains("sample preview") && v.contains("disconnected"))
        }));
        d.active = Panel::AthenaPreview;
        d.frame(vec![Event::PointerGone]);
        d.title().request_focus();
        d.key(Key::Tab);
        assert!(d.outputs().has_focus());
        let id = d.outputs().id;
        activate(Language::Korean);
        d.frame(vec![]);
        assert_eq!(d.outputs().id, id);
        let out = d.key(Key::Enter);
        assert!(out.platform_output.events.iter().any(|e| {
            let info = e.widget_info();
            info.selected == Some(true)
                && info.label.as_deref() == Some("결과물 · 예시 미리보기 닫기")
        }));
        assert!(d.hits == [Panel::AthenaPreview, Panel::AthenaPreview]);
        d.key(Key::Tab);
        assert!(named(&d.key(Key::Enter), "대화 세부정보 및 도구"));
        d.key(Key::Escape);
        d.frame(vec![]);
        let out = d.click(pos2(997., 26.));
        assert!(named(&out, "오른쪽 패널 · 결과물 닫기"));
        assert!(d.hits == [Panel::AthenaPreview; 3]);
    }

    #[test]
    fn another_visit_account_panel_or_layout_never_inherits_the_press() {
        for change in 0..9 {
            let mut d = ready();
            let p = d.outputs().rect.center();
            d.pointer(p, true);
            match change {
                0 => d.generation += 1,
                1 => d.config["environment"]["environmentId"] = json!("other-env"),
                2 => d.thread["id"] = json!("other-thread"),
                3 => d.project["id"] = json!("other-project"),
                4 => d.outputs = Some(Id::new("other-account-clock")),
                5 => d.outputs = None,
                6 => d.active = Panel::Terminal,
                7 => d.width = 920.,
                _ => d.active = Panel::AthenaPreview,
            }
            d.pointer(p, false);
            d.frame(vec![]);
            assert!(d.hits.is_empty() && !d.menu, "change {change}");
        }
    }

    #[test]
    fn preview_tracks_the_resized_panel_without_stealing_the_last_two_controls() {
        let mut d = ready();
        d.active = Panel::AthenaPreview;
        for width in [408., 345., 299.] {
            let rect = Rect::from_min_size(pos2(1024. - width, 52.), vec2(width, 408.));
            d.ctx.data_mut(|data| {
                data.insert_persisted(
                    Id::new("athena-outputs"),
                    egui::containers::panel::PanelState { rect },
                )
            });
            let out = d.frame(vec![]);
            assert_eq!(d.outputs().rect.right(), rect.left() - 60.);
            assert!(position(&out, "Athena · Preview").x > rect.left());
            assert!(named(&d.click(pos2(933., 26.)), "Expand panel"));
            assert!(d.bar.as_ref().unwrap().expand_outputs);
            assert!(d.hits.is_empty());
            assert!(d.title().rect.right() < d.outputs().rect.left());
            assert!(d.outputs().rect.contains(position(&out, "Outputs")));
            assert!(named(
                &d.click(pos2(rect.left() - 27., 26.)),
                "Thread details and tools"
            ));
            d.key(Key::Escape);
            d.frame(vec![]);
            assert!(named(&d.click(pos2(965., 26.)), "Terminal"));
            assert!(named(
                &d.click(pos2(997., 26.)),
                "Close right panel · Outputs"
            ));
            assert!(d.hits == [Panel::Terminal, Panel::AthenaPreview]);
            d.hits.clear();
        }
        d.width = 532.;
        d.frame(vec![]);
        assert!(d.title().rect.right() < d.outputs().rect.left());
        assert!(d.outputs().rect.left() > 256.);
    }

    #[test]
    fn split_reserves_the_current_thread_before_truncating_the_project() {
        let mut d = ready();
        d.active = Panel::AthenaPreview;
        d.project["title"] = json!("Very long project name ".repeat(12));
        d.thread["title"] = json!("Long conversation ".repeat(12));
        d.frame(vec![]);
        let ids = [d.title().id, d.outputs().id];
        d.title().request_focus();
        for width in [1024., 1023., 1170.] {
            d.width = width;
            for panel in [360., 408.] {
                let rect = Rect::from_min_size(pos2(width - panel, 52.), vec2(panel, 408.));
                d.ctx.data_mut(|data| {
                    data.insert_persisted(
                        Id::new("athena-outputs"),
                        egui::containers::panel::PanelState { rect },
                    )
                });
                let out = d.frame(vec![]);
                assert_eq!([d.title().id, d.outputs().id], ids);
                assert!(d.title().has_focus());
                assert_eq!(d.title().rect.width(), 40.);
                assert_eq!(d.title().rect.right() + 12., d.outputs().rect.left());
                assert_eq!(d.outputs().rect.width() > ICON, width >= 1024.);
                let project = out
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == paint::project_name(&d.project) => {
                            Some(s.clip_rect)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(project.right() + 29., d.title().rect.left());
            }
        }
    }

    #[test]
    fn resizing_over_a_held_title_cannot_open_its_menu_or_toggle_outputs() {
        let mut d = ready();
        d.active = Panel::AthenaPreview;
        d.thread["title"] = json!("Long title for a resizable panel".repeat(4));
        let resize = |d: &Driver, width| {
            let rect = Rect::from_min_size(pos2(d.width - width, 52.), vec2(width, 408.));
            d.ctx.data_mut(|data| {
                data.insert_persisted(
                    Id::new("athena-outputs"),
                    egui::containers::panel::PanelState { rect },
                )
            });
        };
        resize(&d, 360.);
        d.frame(vec![]);
        d.frame(vec![]);
        let title = d.title().id;
        let p = d.title().rect.right_center() - vec2(20., 0.);
        d.pointer(p, true);
        resize(&d, 408.);
        d.pointer(p, false);
        assert!(d.outputs().rect.contains(p));
        assert!(!d.title().rect.contains(p));
        d.frame(vec![]);
        assert!(!d.menu && d.hits.is_empty());
        assert_eq!(title, d.title().id);
        d.title().request_focus();
        d.key(Key::Enter);
        assert!(d.menu && d.hits.is_empty());
    }

    #[test]
    fn focus_loss_and_autorepeat_do_not_retoggle_outputs() {
        let mut d = ready();
        let key = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        d.outputs().request_focus();
        // egui derives repeat from key state, not the incoming repeat flag.
        d.frame(vec![key(Key::Enter, true)]);
        assert!(d.hits == [Panel::AthenaPreview]);
        d.frame(vec![key(Key::Enter, true)]);
        assert!(d.hits == [Panel::AthenaPreview]);
        d.frame(vec![key(Key::Enter, false)]);
        d.outputs().request_focus();
        d.frame(vec![Event::WindowFocused(false), key(Key::Space, true)]);
        assert!(d.hits == [Panel::AthenaPreview]);
    }
}

#[test]
fn inter_header_preserves_hit_rects_focus_and_the_outputs_breakpoint() {
    use crate::locale::{Language, activate};
    for locale in [Language::English, Language::Korean] {
        let mut d = Driver::new();
        activate(locale);
        let outputs = tr("Outputs", "결과물");
        d.thread["title"] = json!("New thread");
        let bounds = |d: &Driver| {
            [d.title(), d.outputs()].map(|r| (r.id, r.rect, r.interact_rect, r.enabled()))
        };
        let widths = [1440., 1024., 1023., 840., 532.];
        let before = widths.map(|w| {
            d.width = w;
            d.frame(vec![]);
            bounds(&d)
        });
        d.title().request_focus();
        let mut fonts = egui::FontDefinitions::default();
        heading::install(&mut fonts);
        d.ctx.set_fonts(fonts);
        for dark in [false, true] {
            apply(&d.ctx, dark, [61, 91, 203]);
            for (w, old) in widths.into_iter().zip(before) {
                d.width = w;
                let out = d.frame(vec![]);
                assert_eq!(bounds(&d), old);
                assert!(d.title().has_focus());
                let mut seen = Vec::new();
                for s in &out.shapes {
                    if let Shape::Text(t) = &s.shape {
                        let value = t.galley.text();
                        if ["Sample Project", "New thread", outputs].contains(&value) {
                            let f = &t.galley.job.sections[0].format;
                            assert!(matches!(f.font_id.family, egui::FontFamily::Name(_)));
                            assert_eq!((f.font_id.size, f.line_height), (14., Some(20.)));
                            assert_eq!(t.galley.rows.len(), 1);
                            if w >= 840. {
                                assert!(!t.galley.elided, "{value} at {w}");
                            }
                            if value == outputs {
                                let rect = Rect::from_min_size(t.pos, t.galley.size());
                                assert!(d.outputs().rect.contains_rect(rect));
                            }
                            seen.push(value);
                        }
                    }
                }
                assert_eq!(seen.contains(&outputs), w >= 1024.);
                if w >= 840. {
                    assert!(seen.contains(&"Sample Project") && seen.contains(&"New thread"));
                }
            }
        }
    }
}
