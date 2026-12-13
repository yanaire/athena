use super::*;
use crate::locale::{Language, activate};
use egui::{Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Shape};

struct Demo {
    ctx: Context,
    view: Vec2,
    tab: usize,
    open: bool,
    requests: Vec<usize>,
    page: Option<(Id, Rect)>,
}

impl Demo {
    fn new(view: Vec2, language: Language, dark: bool) -> Self {
        activate(language);
        let ctx = Context::default();
        theme::apply(&ctx, dark, [61, 91, 203]);
        let mut d = Self {
            ctx,
            view,
            tab: 0,
            open: true,
            requests: vec![],
            page: None,
        };
        d.draw(vec![]);
        d.draw(vec![]);
        d
    }
    fn draw(&mut self, events: Vec<Event>) -> FullOutput {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.view)),
            events,
            ..Default::default()
        };
        self.ctx.run(raw, |ctx| {
            show(ctx, self.tab, &mut self.open, |ui, height, requested| {
                if let Some(tab) = requested {
                    self.requests.push(tab);
                    self.tab = tab;
                }
                let out = egui::ScrollArea::vertical()
                    .id_salt(("prefs", self.tab))
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label("Test page");
                    });
                self.page = Some((out.id, out.inner_rect));
            });
        })
    }
    fn pointer(&mut self, pos: Pos2, pressed: bool) -> FullOutput {
        self.draw(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ])
    }
    fn key(&mut self, key: Key) -> FullOutput {
        let stroke = |pressed| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]
        };
        let output = self.draw(stroke(true));
        self.draw(stroke(false));
        output
    }
}

fn text(out: &FullOutput, name: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|s| {
            let Shape::Text(t) = &s.shape else {
                return None;
            };
            let rect = Rect::from_min_size(t.pos, t.galley.size());
            (t.galley.text() == name && s.clip_rect.expand(0.5).contains_rect(rect)).then_some(rect)
        })
        .unwrap_or_else(|| panic!("missing or clipped: {name}"))
}

#[test]
fn wide_and_wrapped_layouts_keep_thirteen_real_settings_and_page_state() {
    for language in [Language::English, Language::Korean] {
        for dark in [false, true] {
            let mut d = Demo::new(vec2(1024., 656.), language, dark);
            let initial = d.page.unwrap().0;
            for (size, margin) in [
                (vec2(1024., 656.), 40.),
                (vec2(1023., 656.), 24.),
                (vec2(1280., 800.), 40.),
            ] {
                d.view = size;
                let out = d.draw(vec![]);
                let expected = Rect::from_min_size(
                    egui::pos2(margin, margin),
                    size - Vec2::splat(margin * 2.),
                );
                let area = d
                    .ctx
                    .memory(|m| m.area_rect(Id::new("preferences")))
                    .unwrap();
                assert_eq!(area, expected);
                let (id, body) = d.page.unwrap();
                assert_eq!(initial, id);
                assert_eq!(body.left(), margin + 1. + RAIL + 24.);
                for tab in 0..LABELS.len() {
                    let row = text(&out, label(tab));
                    assert!(row.right() < area.left() + RAIL);
                    assert!(area.contains_rect(row));
                }
            }
            d.view = vec2(840., 560.);
            d.draw(vec![]);
            let out = d.draw(vec![]);
            assert_eq!(initial, d.page.unwrap().0);
            assert!(d.page.unwrap().1.left() < 82.);
            for tab in 0..LABELS.len() {
                assert!(text(&out, label(tab)).bottom() < d.page.unwrap().1.top());
            }
            assert!(d.requests.is_empty());
        }
    }
}

#[test]
fn grouped_rows_keep_original_tab_numbers_and_names_for_pointer_and_keyboard() {
    let mut d = Demo::new(vec2(1440., 900.), Language::English, false);
    for tab in 0..LABELS.len() {
        let pos = text(&d.draw(vec![]), label(tab)).center();
        d.pointer(pos, true);
        let output = d.pointer(pos, false);
        assert_eq!(d.requests, vec![tab]);
        d.requests.clear();
        assert!(
            output
                .platform_output
                .events
                .iter()
                .any(|e| e.widget_info().label.as_deref() == Some(label(tab)))
        );
    }
    let mut d = Demo::new(vec2(1024., 656.), Language::Korean, true);
    for _ in 0..5 {
        let output = d.key(Key::Tab);
        if output
            .platform_output
            .events
            .iter()
            .any(|ev| ev.widget_info().label.as_deref() == Some(label(4)))
        {
            break;
        }
    }
    assert!(d.requests.is_empty());
    d.key(Key::Enter);
    assert_eq!(d.requests, vec![4]);
}

#[test]
fn resize_during_press_does_not_activate_another_section_and_close_still_dismisses() {
    let mut d = Demo::new(vec2(1024., 656.), Language::English, false);
    let pos = text(&d.draw(vec![]), label(4)).center();
    d.pointer(pos, true);
    d.view = vec2(840., 560.);
    d.draw(vec![]);
    let other = text(&d.draw(vec![]), label(2)).center();
    d.pointer(other, false);
    assert!(d.requests.is_empty());
    d.view = vec2(1024., 656.);
    d.draw(vec![]);
    d.draw(vec![]);
    let close = egui::pos2(959., 65.);
    d.pointer(close, true);
    d.pointer(close, false);
    assert!(!d.open);
    assert!(d.requests.is_empty());
}

#[test]
fn switching_into_a_wide_form_and_back_preserves_the_real_page_selection() {
    for (tab, min) in [
        (8, 954_f32),
        (7, 640.),
        (2, 820.),
        (3, 640.),
        (11, 820.),
        (12, 820.),
    ] {
        let mut d = Demo::new(vec2(1024., 656.), Language::English, false);
        let pos = text(&d.draw(vec![]), label(tab)).center();
        d.pointer(pos, true);
        d.pointer(pos, false);
        d.draw(vec![]);
        let out = d.draw(vec![]);
        assert_eq!(d.requests, vec![tab]);
        let (id, form) = d.page.unwrap();
        assert!(form.width() >= min.min(942.));
        if matches!(tab, 3 | 7) {
            assert!(text(&out, label(tab)).right() < form.left());
        } else {
            assert!(text(&out, label(tab)).bottom() < form.top());
        }
        d.view = vec2(1440., 900.);
        d.draw(vec![]);
        let out = d.draw(vec![]);
        let (wide_id, wide_form) = d.page.unwrap();
        assert_eq!(id, wide_id);
        assert!(wide_form.width() >= min);
        assert!(text(&out, label(tab)).right() < wide_form.left());
        let general = text(&out, label(0)).center();
        d.pointer(general, true);
        d.pointer(general, false);
        assert_eq!(d.requests, vec![tab, 0]);
    }
}

fn section_names(out: &FullOutput) -> Vec<String> {
    out.shapes
        .iter()
        .filter_map(|s| {
            let Shape::Text(t) = &s.shape else {
                return None;
            };
            let name = t.galley.text();
            (t.pos.x < 245. && t.pos.y > 85. && (0..LABELS.len()).any(|tab| label(tab) == name))
                .then(|| name.to_owned())
        })
        .collect()
}

impl Demo {
    fn focus_search(&mut self) {
        let search = text(&self.draw(vec![]), tr("Search sections", "항목 검색")).center();
        self.pointer(search, true);
        self.pointer(search, false);
    }
}

#[test]
fn filter_preserves_visible_section_titles_in_either_language() {
    for (language, query, tab) in [
        (Language::English, "  모양 ", 4),
        (Language::Korean, "KeYboArD", 3),
        (Language::English, "예약 작업", 7),
        (Language::Korean, "  PROVIDERS ", 2),
    ] {
        let mut d = Demo::new(vec2(1024., 656.), language, false);
        let page = d.page;
        d.focus_search();
        let output = d.draw(vec![Event::Text(query.into())]);
        assert_eq!(section_names(&output), vec![label(tab)]);
        d.key(Key::Enter);
        assert!(d.requests.is_empty());
        assert_eq!(page, d.page);
        let pos = text(&d.draw(vec![]), label(tab)).center();
        d.pointer(pos, true);
        d.pointer(pos, false);
        assert_eq!(d.requests, vec![tab]);
        d.view = vec2(1440., 900.);
        let out = d.draw(vec![]);
        text(&out, tr("Search sections", "항목 검색"));
    }
}

#[test]
fn option_terms_match_one_setting_and_do_not_displace_existing_tabs() {
    for language in [Language::English, Language::Korean] {
        let mut d = Demo::new(vec2(1024., 656.), language, false);
        d.focus_search();
        for (query, tab) in [
            (" 한국어 ", 0),
            ("LANGUAGE english", 0),
            ("스레드 알림", 0),
            ("전송  단축키", 0),
            ("단축키", 3),
            ("shortcut", 3),
            ("프로젝트", 1),
            ("프로젝트별로 묶기", 4),
            ("다크 모드", 4),
            ("WiDtH chat", 4),
            ("compact 사이드바", 4),
            ("채팅 너비", 4),
        ] {
            let out = d.draw(vec![Event::Text(query.into())]);
            assert_eq!(section_names(&out), [label(tab)], "{query}");
            d.key(Key::Escape);
            assert!(d.open);
        }
        for query in [
            "language notifications",
            "테마 너비",
            "terminal width",
            "Test page",
        ] {
            let out = d.draw(vec![Event::Text(query.into())]);
            assert!(section_names(&out).is_empty(), "{query}");
            d.key(Key::Escape);
        }
        assert!(d.requests.is_empty());
    }
}

#[test]
fn matching_an_option_requires_explicit_navigation_to_its_real_tab() {
    let mut d = Demo::new(vec2(1024., 656.), Language::English, true);
    let initial = d.page;
    d.focus_search();
    let output = d.draw(vec![Event::Text("Dark".into())]);
    let appearance = text(&output, label(4)).center();
    d.key(Key::Enter);
    assert_eq!(d.page, initial);
    assert!(d.requests.is_empty());
    d.pointer(appearance, true);
    d.pointer(appearance, false);
    assert_eq!(d.requests, [4]);
    text(&d.draw(vec![]), "Search sections");
}

#[test]
fn search_ime_confirmation_and_presses_during_composition_cannot_open_a_page() {
    use egui::ImeEvent;
    let mut d = Demo::new(vec2(1024., 656.), Language::Korean, false);
    d.focus_search();
    d.draw(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("도".into())),
    ]);
    let out = d.draw(vec![]);
    let tool = text(&out, "도구").center();
    d.pointer(tool, true);
    d.pointer(tool, false);
    assert!(d.requests.is_empty());
    let mut d = Demo::new(vec2(1024., 656.), Language::Korean, false);
    d.focus_search();
    d.draw(vec![
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("도".into())),
    ]);
    d.draw(vec![
        Event::Ime(ImeEvent::Commit("도구".into())),
        Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    assert!(d.requests.is_empty());
    assert_eq!(section_names(&d.draw(vec![])), vec!["도구"]);
}

#[test]
fn no_matches_or_escape_or_narrow_resize_never_navigate_or_restore_a_previous_filter() {
    let mut d = Demo::new(vec2(1024., 656.), Language::English, true);
    d.focus_search();
    let out = d.draw(vec![Event::Paste("Test page".into())]);
    assert!(section_names(&out).is_empty());
    text(&out, "No matching sections");
    d.key(Key::Escape);
    let out = d.draw(vec![]);
    text(&out, "Search sections");
    assert_eq!(section_names(&out).len(), LABELS.len());
    d.draw(vec![Event::Text("Voice".into())]);
    d.view = vec2(840., 560.);
    d.draw(vec![]);
    d.view = vec2(1024., 656.);
    let out = d.draw(vec![]);
    text(&out, "Search sections");
    assert_eq!(section_names(&out).len(), LABELS.len());
    assert!(d.requests.is_empty());
}

#[test]
fn pressing_clear_or_changing_the_filter_during_a_press_never_chooses_a_section() {
    let mut d = Demo::new(vec2(1024., 656.), Language::English, false);
    d.focus_search();
    let out = d.draw(vec![Event::Text("voice".into())]);
    let clear = egui::pos2(259., 65.);
    d.pointer(clear, true);
    let cleared = d.pointer(clear, false);
    assert!(
        cleared
            .platform_output
            .events
            .iter()
            .any(|e| e.widget_info().label.as_deref() == Some("Clear search"))
    );
    assert_eq!(section_names(&d.draw(vec![])).len(), LABELS.len());
    assert!(d.requests.is_empty());
    let row = text(&out, "Voice").center();
    let press = Event::PointerButton {
        pos: row,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    };
    d.draw(vec![
        Event::Text("voice".into()),
        Event::PointerMoved(row),
        press,
    ]);
    d.pointer(row, false);
    assert!(d.requests.is_empty());
}

#[test]
fn search_result_only_opens_after_keyboard_focus_leaves_the_field() {
    let mut d = Demo::new(vec2(1024., 656.), Language::English, false);
    d.focus_search();
    d.draw(vec![Event::Text("단축키".into())]);
    d.key(Key::Enter);
    assert!(d.requests.is_empty());
    let mut focused = false;
    for _ in 0..4 {
        if d.key(Key::Tab)
            .platform_output
            .events
            .iter()
            .any(|e| e.widget_info().label.as_deref() == Some("Keyboard shortcuts"))
        {
            focused = true;
            break;
        }
    }
    assert!(focused);
    assert!(d.requests.is_empty());
    d.key(Key::Enter);
    assert_eq!(d.requests, vec![3]);
}

#[test]
fn backdrop_rejects_drag_across_the_frame_and_only_closes_on_real_outside_click() {
    for width in [840., 1024., 1280.] {
        let mut d = Demo::new(vec2(width, 656.), Language::English, false);
        let layer = d.ctx.memory(|m| m.top_modal_layer()).unwrap();
        assert_eq!(layer.id, Id::new("preferences"));
        let outside = egui::pos2(5., 21.);
        let inside = text(&d.draw(vec![]), label(4)).center();
        d.pointer(inside, true);
        d.pointer(outside, false);
        assert!(d.open);
        assert!(d.requests.is_empty());
        d.pointer(outside, true);
        d.pointer(inside, false);
        assert!(d.open);
        assert!(d.requests.is_empty());
        d.pointer(outside, true);
        d.pointer(outside, false);
        assert!(!d.open);
        assert!(d.requests.is_empty());
    }
}

#[test]
fn repeated_escape_and_ime_cancellation_do_not_dismiss_settings() {
    let mut d = Demo::new(vec2(1024., 656.), Language::Korean, true);
    let key = |pressed, repeat| Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };
    // egui derives repeat from the down-state, not the incoming repeat bit.
    // Keep Esc physically down while the IME cancellation frame passes.
    d.draw(vec![Event::Ime(egui::ImeEvent::Disabled), key(true, false)]);
    assert!(d.open);
    d.draw(vec![key(true, true)]);
    d.draw(vec![key(false, false)]);
    assert!(d.open);
    d.key(Key::Escape);
    assert!(!d.open);
    assert!(d.requests.is_empty());
}

#[test]
fn shortcuts_and_scheduled_tasks_share_the_same_rail_across_tab_changes() {
    for language in [Language::English, Language::Korean] {
        for width in [978., 1023., 1024.] {
            let mut d = Demo::new(vec2(width, 656.), language, false);
            let (_, body) = d.page.unwrap();
            let mut shortcuts = None;
            for tab in [3, 7, 3] {
                let row = text(&d.draw(vec![]), label(tab));
                assert!(row.right() < body.left());
                d.pointer(row.center(), true);
                d.pointer(row.center(), false);
                assert_eq!(d.page.unwrap().1, body);
                let out = d.draw(vec![]);
                let (id, after) = d.page.unwrap();
                assert_eq!(after, body);
                assert_eq!(text(&out, label(tab)), row);
                if tab == 3 {
                    assert_eq!(*shortcuts.get_or_insert(id), id);
                }
            }
            assert_eq!(d.requests, [3, 7, 3]);
        }
    }
}
