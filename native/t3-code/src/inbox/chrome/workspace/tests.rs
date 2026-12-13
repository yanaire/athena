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
