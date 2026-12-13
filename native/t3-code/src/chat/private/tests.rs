// Only inert sample values are ever passed to the card. There is no
// Workspace, transport, vault, provider or file operation in these tests.
use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

#[derive(Default)]
struct View {
    ctx: Context,
    answers: Answers,
    screen: BTreeMap<String, Pos2>,
}

impl View {
    fn draw(&mut self, item: &Value, enabled: bool, events: Vec<Event>) -> Option<Value> {
        let mut result = None;
        let config = json!({"settings":{"secretProviders":{"a":{"label":"예시 저장소"}}}});
        let out = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(460., 430.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    result = self.answers.private_card(ui, item, &config, enabled);
                });
            },
        );
        self.screen = out
            .shapes
            .into_iter()
            .filter_map(|clip| {
                let Shape::Text(t) = clip.shape else {
                    return None;
                };
                let center = t.pos + t.galley.rect.center().to_vec2();
                clip.clip_rect
                    .contains(center)
                    .then(|| (t.galley.text().into(), center))
            })
            .collect();
        result
    }
    fn show(&mut self, item: &Value, enabled: bool) {
        for _ in 0..3 {
            assert!(self.draw(item, enabled, vec![]).is_none());
        }
    }
    fn choose(&mut self, item: &Value, enabled: bool, label: &str) -> Option<Value> {
        let pos = self.screen[label];
        let tap = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert!(
            self.draw(item, enabled, vec![Event::PointerMoved(pos), tap(true)])
                .is_none()
        );
        self.draw(item, enabled, vec![tap(false)])
    }
}

#[test]
fn private_instruction_localization_keeps_the_delivery_warning_and_request_identity() {
    for (delivery, button, korean) in [
        ("reference", "Share reference", "참조 전달"),
        ("file", "Share via file", "파일로 전달"),
    ] {
        let item = json!({"id":"synthetic","label":"요청 내용","reason":"Example only","delivery":delivery});
        let mut view = View::default();
        activate(Language::default());
        view.show(&item, true);
        for title in [
            "Private input",
            "요청 내용",
            "Example only",
            "Enter manually",
            "Decline",
            button,
        ] {
            assert!(view.screen.contains_key(title), "{title}");
        }
        let file = delivery == "file";
        assert_eq!(
            view.screen.keys().any(|s| s.contains("one-time reference")),
            !file
        );
        assert_eq!(
            view.screen.keys().any(|s| s.contains("commands can read")),
            file
        );
        assert_eq!(view.screen.keys().any(|s| s.contains("24 hours")), file);
        assert!(view.choose(&item, true, button).is_none());
        view.answers
            .private
            .fields
            .insert(String::new(), "입력예시".into());
        activate(Language::Korean);
        view.show(&item, true);
        for title in [
            "비공개 입력",
            "요청 내용",
            "Example only",
            "직접 입력",
            "거절",
            korean,
        ] {
            assert!(view.screen.contains_key(title), "{title}");
        }
        assert_eq!(view.answers.private.id, "synthetic");
        assert_eq!(view.answers.private.fields[""], "입력예시");
        assert!(!view.screen.keys().any(|s| s.contains("입력예시")));
        assert_eq!(
            view.choose(&item, true, korean),
            Some(json!({"type":"save","secret":"입력예시"}))
        );
        assert!(view.answers.private.fields.is_empty());
    }
    activate(Language::English);
}

#[test]
fn disabled_private_controls_do_not_accept_or_decline_and_new_requests_start_empty() {
    activate(Language::default());
    let mut view = View::default();
    let mut item = json!({"id":"a","label":"fixture","delivery":"file","fields":[{"name":"one","label":"별도 항목"}]});
    view.show(&item, false);
    view.answers
        .private
        .fields
        .insert("one".to_owned(), "example".into());
    view.show(&item, false);
    assert!(view.screen.contains_key("별도 항목"));
    for label in ["Share via file", "Decline"] {
        assert!(view.choose(&item, false, label).is_none());
    }
    item["id"] = json!("b");
    view.show(&item, true);
    assert_eq!(view.answers.private.fields["one"], "");
    assert!(view.choose(&item, true, "Share via file").is_none());
    assert_eq!(
        view.choose(&item, true, "Decline"),
        Some(json!({"type":"decline"}))
    );
    assert!(view.answers.private.fields.is_empty());
}

fn event(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn keyboard(key: egui::Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn a_held_decline_belongs_to_the_request_visit_not_the_label() {
    activate(Language::English);
    let a = json!({"id":"a", "label":"Same prompt","delivery":"reference"});
    let b = json!({"id":"b", "label":"Same prompt","delivery":"reference"});
    // Different request, A→B→A, and a different visit reusing the same request ID.
    for route in 0..3 {
        let mut v = View::default();
        v.show(&a, true);
        let pos = v.screen["Decline"];
        assert!(
            v.draw(&a, true, vec![Event::PointerMoved(pos), event(pos, true)])
                .is_none()
        );
        let now = match route {
            0 => &b,
            1 => {
                v.show(&b, true);
                &a
            }
            _ => {
                // App::switch resets Answers.
                v.answers = Default::default();
                &a
            }
        };
        assert!(v.draw(now, true, vec![event(pos, false)]).is_none());
        v.show(now, true);
        assert_eq!(
            v.choose(now, true, "Decline"),
            Some(json!({"type":"decline"}))
        );
        assert!(v.draw(now, true, vec![]).is_none());
    }
}

#[test]
fn keyboard_confirmation_cannot_follow_a_replaced_private_card() {
    use egui::Key;
    activate(Language::English);
    let a = json!({"id":"a", "label":"Same prompt","delivery":"reference","placeholder":"Example"});
    let b = json!({"id":"b", "label":"Same prompt","delivery":"reference","placeholder":"Example"});
    for (replace, filled) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut v = View::default();
        v.show(&a, true);
        assert!(v.choose(&a, true, "Example").is_none());
        if filled {
            assert!(
                v.draw(&a, true, vec![Event::Text("example".into())])
                    .is_none()
            );
        }
        let field = v.ctx.memory(|m| m.focused()).unwrap();
        assert!(
            v.draw(
                &a,
                true,
                vec![keyboard(Key::Tab, true), keyboard(Key::Tab, false)]
            )
            .is_none()
        );
        v.show(&a, true);
        let action = v.ctx.memory(|m| m.focused()).unwrap();
        assert_ne!(field, action);
        let answer = v.draw(
            if replace { &b } else { &a },
            true,
            vec![keyboard(Key::Enter, true), keyboard(Key::Enter, false)],
        );
        let expected = if filled {
            json!({"type":"save","secret":"example"})
        } else {
            json!({"type":"decline"})
        };
        assert_eq!(answer, (!replace).then_some(expected));
        assert!(
            v.draw(
                if replace { &b } else { &a },
                true,
                vec![keyboard(Key::Enter, true)]
            )
            .is_none()
        );
    }
}
