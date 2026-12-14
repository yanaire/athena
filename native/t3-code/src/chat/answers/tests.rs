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

fn request_sample(id: &str) -> Value {
    json!({"type":"approval_request","id":id,"requestKind":"command","prompt":"Same example","options":[{"decision":"accept"},{"decision":"acceptForSession"},{"decision":"decline"},{"decision":"cancel"}]})
}
fn gesture(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}
fn keystroke(key: egui::Key, repeat: bool) -> Vec<Event> {
    [true, false]
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: repeat && pressed,
            modifiers: Modifiers::NONE,
        })
        .to_vec()
}
impl Card {
    fn shown(item: &Value) -> Self {
        let mut v = Self::default();
        for _ in 0..3 {
            assert!(v.frame(item, vec![]).is_none());
        }
        v
    }
}

#[test]
fn response_click_is_scoped_to_the_current_visit() {
    activate(Language::English);
    let a = request_sample("a");
    let b = request_sample("b");
    for (label, decision) in [
        ("Approve", "accept"),
        ("Always allow this session", "acceptForSession"),
        ("Decline", "decline"),
        ("Cancel", "cancel"),
        ("Stop", ""),
    ] {
        for route in 0..3 {
            let mut c = Card::shown(&a);
            let pos = c.labels[label];
            assert!(c.frame(&a, gesture(pos, true)).is_none());
            let now = match route {
                0 => &b,
                1 => {
                    assert!(c.frame(&b, vec![]).is_none());
                    &a
                }
                _ => {
                    c.answers = Default::default();
                    &a
                }
            };
            assert!(c.frame(now, gesture(pos, false)).is_none());
            let expected = if decision.is_empty() {
                json!({"type":"thread.stop"})
            } else {
                json!({"type":"runtime-request.respond","requestId":now["id"],"decision":decision})
            };
            assert_eq!(c.click(now, label), Some(expected));
        }
    }
}
#[test]
fn held_selection_or_submission_does_not_move_to_a_replacement_question() {
    activate(Language::English);
    for multi in [false, true] {
        let a = json!({"type":"user_input_request","id":"a","questions":[{"id":"q","question":"Same prompt","required":false,"multiSelect":multi,"options":[{"label":"Same label","value":"choice"}]}]});
        let mut b = a.clone();
        b["id"] = json!("b");
        for label in ["Same label", "Submit answer"] {
            let mut c = Card::shown(&a);
            let p = c.labels[label];
            assert!(c.frame(&a, gesture(p, true)).is_none());
            assert!(c.frame(&b, gesture(p, false)).is_none());
            assert!(c.answers.typed["q"].is_empty() && c.answers.selected["q"].is_empty());
            assert!(c.click(&b, "Same label").is_none());
            let expected = if multi {
                json!(["choice"])
            } else {
                json!("choice")
            };
            assert_eq!(
                c.click(&b, "Submit answer"),
                Some(
                    json!({"type":"runtime-request.respond","requestId":"b","answers":{"q":expected}})
                )
            );
        }
    }
}
#[test]
fn focused_approval_does_not_carry_to_next_request_or_repeat() {
    use egui::Key;
    activate(Language::English);
    let a = request_sample("a");
    let b = request_sample("b");
    for key in [Key::Enter, Key::Space] {
        for replace in [false, true] {
            let mut c = Card::shown(&a);
            for _ in 0..2 {
                assert!(c.frame(&a, keystroke(Key::Tab, false)).is_none());
                assert!(c.frame(&a, vec![]).is_none());
            }
            let now = if replace { &b } else { &a };
            let reply = c.frame(now, keystroke(key, false));
            assert_eq!(
                reply,
                (!replace).then(
                    || json!({"type":"runtime-request.respond","requestId":"a","decision":"accept"})
                )
            );
            assert!(c.frame(now, keystroke(key, true)).is_none());
        }
    }
}

fn scoped_request(kind: &str, label: &str) -> Value {
    let mut item = request_sample("scope");
    item["requestKind"] = json!(kind);
    item["options"][0]["label"] = json!(label);
    item
}

#[test]
fn exact_approval_scopes_keep_the_original_choice_in_each_language() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        for (kind, en, ko) in [
            ("command", "Allow once", "한 번 허용"),
            ("file-change", "Allow once", "한 번 허용"),
            ("permission", "Allow for this turn", "이번 턴 동안 허용"),
        ] {
            let item = scoped_request(kind, en);
            let mut card = Card::shown(&item);
            let label = if language == Language::Korean { ko } else { en };
            assert_eq!(
                card.click(&item, label),
                Some(json!({
                    "type":"runtime-request.respond", "requestId":"scope", "decision":"accept"
                }))
            );
            assert!(card.frame(&item, vec![]).is_none());
        }
        for item in [
            scoped_request("command", "Allow for this turn"),
            scoped_request("permission", "Allow for this turn "),
            scoped_request("permission", "Allow this"),
            request_sample("missing"),
        ] {
            let card = Card::shown(&item);
            assert!(card.labels.contains_key(tr("Approve", "한 번 허용")));
            assert!(
                !card
                    .labels
                    .contains_key(tr("Allow for this turn", "이번 턴 동안 허용"))
            );
        }
    }
    activate(Language::English);
}

#[test]
fn an_approval_cannot_outlive_its_displayed_scope_or_position() {
    activate(Language::English);
    let once = scoped_request("command", "Allow once");
    let turn = scoped_request("permission", "Allow for this turn");
    let mut reordered = once.clone();
    reordered["options"].as_array_mut().unwrap().swap(0, 2);
    for (a, label, b) in [
        (&once, "Allow once", &turn),
        (&turn, "Allow for this turn", &once),
        (&once, "Allow once", &reordered),
        (&once, "Decline", &reordered),
    ] {
        for back in [false, true] {
            let mut card = Card::shown(a);
            let p = card.labels[label];
            assert!(card.frame(a, gesture(p, true)).is_none());
            let current = if back {
                assert!(card.frame(b, vec![]).is_none());
                a
            } else {
                b
            };
            assert!(card.frame(current, gesture(p, false)).is_none());
        }
    }
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut card = Card::shown(&once);
        for _ in 0..2 {
            assert!(
                card.frame(&once, keystroke(egui::Key::Tab, false))
                    .is_none()
            );
            assert!(card.frame(&once, vec![]).is_none());
        }
        assert!(card.frame(&turn, keystroke(key, false)).is_none());
    }
}

fn approval_focus(item: &Value, stops: usize) -> Card {
    let mut card = Card::shown(item);
    for _ in 0..stops {
        assert!(card.frame(item, keystroke(egui::Key::Tab, false)).is_none());
        assert!(card.frame(item, vec![]).is_none());
    }
    card
}

#[test]
fn explicit_approvals_require_one_fresh_activation() {
    use egui::{ImeEvent, Key};
    let item = scoped_request("permission", "Allow for this turn");
    for (tabs, decision) in [(2, "accept"), (3, "acceptForSession")] {
        for key in [Key::Enter, Key::Space] {
            let mut c = approval_focus(&item, tabs);
            let down = keystroke(key, false)[0].clone();
            let up = keystroke(key, false)[1].clone();
            // A held key in a rejected batch stays a repeat until the matching release.
            assert!(c.frame(&item, vec![down.clone(), Event::Copy]).is_none());
            assert!(c.frame(&item, vec![down, up]).is_none());
            for other in [
                Event::Ime(ImeEvent::Commit("한".into())),
                Event::Text("x".into()),
                Event::Cut,
                Event::Paste("test".into()),
            ] {
                let mut mixed = keystroke(key, false);
                mixed.push(other);
                assert!(c.frame(&item, mixed).is_none());
            }
            let mut both = keystroke(key, false);
            both.extend(keystroke(Key::Enter, false));
            assert!(c.frame(&item, both).is_none());
            assert!(
                c.frame(&item, vec![Event::Ime(ImeEvent::Preedit("ㅎ".into()))])
                    .is_none()
            );
            assert!(c.frame(&item, keystroke(key, false)).is_none());
            assert!(
                c.frame(&item, vec![Event::Ime(ImeEvent::Disabled)])
                    .is_none()
            );
            let mut clean = keystroke(key, false);
            if key == Key::Space {
                clean.push(Event::Text(" ".into()));
            }
            assert_eq!(
                c.frame(&item, clean),
                Some(json!({
                    "type":"runtime-request.respond", "requestId":"scope", "decision":decision
                }))
            );
        }
    }
}

#[test]
fn approval_rejects_a_mixed_mouse_down_hold_or_release() {
    activate(Language::English);
    let item = scoped_request("command", "Allow once");
    for label in ["Allow once", "Always allow this session"] {
        for noise in 0..3 {
            let mut card = Card::shown(&item);
            let p = card.labels[label];
            for (index, mut events) in [gesture(p, true), vec![], gesture(p, false)]
                .into_iter()
                .enumerate()
            {
                if noise == index {
                    events.push(Event::Ime(egui::ImeEvent::Commit("한".into())));
                }
                assert!(card.frame(&item, events).is_none());
            }
            assert!(card.click(&item, label).is_some());
        }
    }
}

mod minimum;

#[test]
fn questionnaire_can_grow_past_the_previous_composer_measurement() {
    activate(Language::English);
    let ctx = Context::default();
    let mut answers = Answers::default();
    let item = json!({"type":"user_input_request","id":"height", "questions":[
        {"id":"scope","multiSelect":true,"required":true,"minSelections":2,
         "question":"What should be reviewed?","allowCustomAnswer":true,
         "options":[{"label":"Source"}, {"label":"Tests"}]}]});
    let mut height = 112.;
    for pass in 0..4 {
        let frame = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 560.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let bounds =
                        Rect::from_min_size(egui::pos2(24., 525. - height), vec2(580., height));
                    let mut card = ui.new_child(egui::UiBuilder::new().max_rect(bounds));
                    assert!(answers.draw(&mut card, &item).is_none());
                    height = card.min_rect().height();
                });
            },
        );
        if pass == 3 {
            for label in [
                "Source",
                "Tests",
                "Type your answer",
                "Select at least 2 · 0 selected",
                "Submit answer",
            ] {
                assert!(
                    frame.shapes.iter().any(|s| {
                        let Shape::Text(t) = &s.shape else {
                            return false;
                        };
                        t.galley.text() == label
                            && s.clip_rect
                                .contains(t.pos + t.galley.rect.center().to_vec2())
                    }),
                    "not visible: {label}, card height: {height}"
                );
            }
            assert!((112.0..305.0).contains(&height));
        }
    }
}
