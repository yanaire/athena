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
