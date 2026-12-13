use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

// Exercise the real card and capture only its return value, never a workspace.
#[derive(Default)]
struct Card {
    ctx: Context,
    answers: Answers,
    labels: HashMap<String, Pos2>,
}

impl Card {
    fn frame(&mut self, item: &Value, events: Vec<Event>) -> Option<Value> {
        let mut result = None;
        let frame = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 400.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    result = self.answers.draw(ui, item);
                });
            },
        );
        self.labels = frame
            .shapes
            .into_iter()
            .filter_map(|c| {
                let Shape::Text(t) = c.shape else { return None };
                let center = t.pos + t.galley.rect.center().to_vec2();
                c.clip_rect
                    .contains(center)
                    .then(|| (t.galley.text().into(), center))
            })
            .collect();
        result
    }

    fn click(&mut self, item: &Value, label: &str) -> Option<Value> {
        let pos = *self
            .labels
            .get(label)
            .unwrap_or_else(|| panic!("missing {label}: {:?}", self.labels.keys()));
        let pointer = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        assert!(self.frame(item, pointer(true)).is_none());
        self.frame(item, pointer(false))
    }
}

#[test]
fn translated_controls_keep_the_exact_request_and_decision() {
    let item = json!({"type":"approval_request","id":"rq-1","requestKind":"command",
        "prompt":"처음 말한 그대로", "options":[
            {"decision":"decline"},{"decision":"accept"},{"decision":"acceptForSession"},
            {"decision":"cancel"},{"decision":"custom","label":"제공자 옵션"}]});
    for language in [Language::default(), Language::Korean] {
        activate(language);
        let ko = language == Language::Korean;
        for (en, korean, decision) in [
            ("Approve", "한 번 허용", "accept"),
            (
                "Always allow this session",
                "세션 동안 허용",
                "acceptForSession",
            ),
            ("Decline", "거절", "decline"),
            ("Cancel", "취소", "cancel"),
            ("Stop", "중지", ""),
        ] {
            let mut card = Card::default();
            for _ in 0..2 {
                assert!(card.frame(&item, vec![]).is_none());
            }
            for label in [
                if ko {
                    "응답 필요"
                } else {
                    "Response required"
                },
                "처음 말한 그대로",
                "제공자 옵션",
            ] {
                assert!(
                    card.labels.contains_key(label),
                    "missing {label}: {:?}",
                    card.labels.keys()
                );
            }
            let expected = if decision.is_empty() {
                json!({"type":"thread.stop"})
            } else {
                json!({"type":"runtime-request.respond","requestId":"rq-1","decision":decision})
            };
            assert_eq!(
                card.click(&item, if ko { korean } else { en }),
                Some(expected)
            );
            assert!(card.frame(&item, vec![]).is_none());
        }
    }
    activate(Language::default());
}

#[test]
fn changing_language_preserves_typed_text_and_option_values() {
    activate(Language::default());
    let item = json!({"type":"user_input_request","id":"rq-2","questions":[
        {"id":"q1","question":"어떤 문장?"},
        {"id":"q2","question":"Which option?", "options":[{"label":"첫 번째","value":"one"}]}
    ]});
    let mut card = Card::default();
    for _ in 0..2 {
        assert!(card.frame(&item, vec![]).is_none());
    }
    assert!(card.click(&item, "Submit answers").is_none());
    assert!(card.click(&item, "Type your answer").is_none());
    assert!(
        card.frame(&item, vec![Event::Text("안녕 🖐".into())])
            .is_none()
    );
    activate(Language::Korean);
    assert!(card.frame(&item, vec![]).is_none());
    assert!(card.labels.contains_key("답변 보내기"));
    assert!(card.click(&item, "첫 번째").is_none());
    activate(Language::default());
    assert!(card.frame(&item, vec![]).is_none());
    assert_eq!(
        card.click(&item, "Submit answers"),
        Some(json!({
            "type":"runtime-request.respond","requestId":"rq-2","answers":{"q1":"안녕 🖐","q2":"one"}
        }))
    );
}

#[test]
fn one_question_keeps_the_original_initial_answer() {
    activate(Language::default());
    let item = json!({"type":"user_input_request","id":"single","questions":[
        {"id":"q", "question":"Which?", "initialAnswer":"한국어 😀"}
    ]});
    let mut card = Card::default();
    for _ in 0..2 {
        assert!(card.frame(&item, vec![]).is_none());
    }
    assert_eq!(
        card.click(&item, "Submit answer"),
        Some(json!({
            "type":"runtime-request.respond","requestId":"single","answers":{"q":"한국어 😀"}
        }))
    );
}
