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
        (7, 820.),
        (2, 820.),
        (3, 820.),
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
        assert!(text(&out, label(tab)).bottom() < form.top());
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
