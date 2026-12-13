use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Frame, Pos2, RawInput, Shape};
use serde_json::json;

fn command(i: usize) -> Value {
    // Like Projection::item: no attempt ID, providerTurnId null, not
    // necessarily any output. A name without a real exit is insufficient.
    json!({"threadId":"t","id":format!("c{i}"),"runId":"r","nodeId":"n","providerThreadId":"pt",
        "providerTurnId":null,"ordinal":1_000_000+i,"type":"command_execution","title":null,
        "input":format!("example {i}"),"exitCode":0,"status":"completed",
        "updatedAt":"2026-01-01T00:00:01Z","completedAt":"2026-01-01T00:00:01Z"})
}

fn sample() -> (Value, Value) {
    let thread = json!({"id":"t","projectId":"p","providerInstanceId":"codex-alt"});
    let shell = json!({"projects":[{"id":"p","workspaceRoot":"test"}],"threads":[thread]});
    let at = "2026-01-01T00:00:02Z";
    let detail = json!({
        "thread":thread,
        "runs":[{"id":"r","threadId":"t","rootNodeId":"n","activeAttemptId":"a","providerInstanceId":"codex-alt","providerThreadId":"pt","status":"completed","completedAt":at}],
        "attempts":[{"id":"a","runId":"r","rootNodeId":"n","providerInstanceId":"codex-alt","providerThreadId":"pt","providerTurnId":"v","status":"completed","completedAt":at}],
        "nodes":[{"id":"n","runId":"r","threadId":"t","kind":"root_turn","rootNodeId":"n","parentNodeId":null,"providerThreadId":"pt","providerTurnId":"v","completedAt":at,"status":"completed"}],
        "providerSessions":[{"id":"a","driver":"codex","providerInstanceId":"codex-alt","status":"stopped"}],
        "turnItems":[command(1),command(2)]
    });
    (shell, detail)
}

fn groups(detail: &Value, jump: Option<&str>) -> VecDeque<Group> {
    let target = ThreadTarget {
        env: "e",
        project: "p",
        thread: "t",
        generation: 1,
        shell: &Value::Null,
        detail,
        row: &Value::Null,
    };
    collect(&target, Id::new("sample"), jump)
}

#[test]
fn group_only_adjacent_unambiguous_successes() {
    let (_, mut d) = sample();
    assert_eq!(groups(&d, None).len(), 1);
    let key = groups(&d, None)[0].key;
    d["turnItems"] = json!([command(2), command(1)]);
    assert_ne!(groups(&d, None)[0].key, key);
    d["turnItems"] = json!([command(1),command(2),{"type":"approval_request","id":"approval"},command(3),command(4),command(5)]);
    let g = groups(&d, Some("c4"));
    assert_eq!(g.len(), 2);
    assert_eq!((g[0].first, g[0].members.len(), g[0].reveal), (0, 2, false));
    assert_eq!((g[1].first, g[1].members.len(), g[1].reveal), (3, 3, true));
    assert_eq!(g[0].key, key);
    d["turnItems"][0]["exitCode"] = json!(1);
    assert_eq!(groups(&d, None).len(), 1);
    // Even an unrelated row with a duplicate ID disqualifies that member.
    d["turnItems"][2]["id"] = json!("c4");
    assert!(groups(&d, None).is_empty());
}
#[test]
fn incomplete_failed_other_attempt_or_other_scope_remains_ordinary() {
    for (section, k, v) in [
        ("runs", "activeAttemptId", Value::Null),
        ("runs", "completedAt", Value::Null),
        ("attempts", "status", json!("running")),
        ("attempts", "providerInstanceId", json!("codex")),
        ("nodes", "threadId", json!("foreign")),
        ("nodes", "rootNodeId", json!("other")),
        ("attempts", "providerTurnId", json!("other")),
        ("turnItems", "providerInstanceId", json!("other")),
        ("providerSessions", "threadId", json!("elsewhere")),
        ("providerSessions", "driver", json!("claudeAgent")),
        ("turnItems", "status", json!("failed")),
        ("turnItems", "status", json!("interrupted")),
        ("turnItems", "exitCode", json!("0")),
        ("turnItems", "exitCode", json!(null)),
        ("turnItems", "exitCode", json!(2)),
        ("turnItems", "outputIndicatesFailure", json!(true)),
        ("turnItems", "type", json!("reasoning")),
        ("turnItems", "type", json!("file_change")),
        ("turnItems", "sourceThreadId", json!("foreign")),
        ("turnItems", "environmentId", json!("other")),
        ("turnItems", "attemptId", json!("other")),
        ("turnItems", "runId", json!("other")),
        ("turnItems", "nodeId", json!("other")),
        ("turnItems", "outputOmitted", json!(true)),
        ("turnItems", "backgroundTaskId", json!("task")),
        ("turnItems", "streaming", json!(true)),
        (
            "turnItems",
            "output",
            json!("a\n… output truncated for transport"),
        ),
    ] {
        let (_, mut d) = sample();
        d[section][0][k] = v;
        assert!(groups(&d, None).is_empty(), "{section} {k}");
    }
    for table in ["attempts", "providerSessions", "runs", "nodes", "turnItems"] {
        let (_, mut d) = sample();
        let second = d[table][0].clone();
        d[table].as_array_mut().unwrap().push(second);
        assert!(groups(&d, None).is_empty(), "{table}");
    }
}
#[test]
fn one_localized_header_does_not_renumber_following_controls() {
    let (_, d) = sample();
    for (language, label, width) in [
        (Language::English, "Ran 2 commands", 340.),
        (Language::Korean, "명령 2개 실행함", 280.),
        (Language::English, "", 70.),
    ] {
        activate(language);
        let output = Context::default().run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 200.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        let mut list = Groups {
                            groups: groups(&d, None),
                            ..Default::default()
                        };
                        for slot in 0..2 {
                            let id = ui.next_auto_id();
                            let hidden = list.hidden(ui, slot);
                            assert_eq!(hidden, !label.is_empty());
                            if hidden {
                                assert_ne!(id, ui.next_auto_id());
                            } else {
                                assert_eq!(id, ui.next_auto_id());
                            }
                        }
                    });
            },
        );
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| {
                if let Shape::Text(t) = &s.shape {
                    Some(t.galley.text())
                } else {
                    None
                }
            })
            .collect();
        if label.is_empty() {
            assert!(text.is_empty());
        } else {
            assert_eq!(text, [label]);
        }
        assert!(output.platform_output.commands.is_empty());
    }
    activate(Language::English);
}
#[test]
fn existing_collapsing_header_is_never_auto_folded_underneath_the_user() {
    let (_, d) = sample();
    let mut list = groups(&d, None);
    let group = list.pop_front().unwrap();
    let ctx = Context::default();
    for pass in 0..2 {
        let _ = ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if pass == 0 {
                    ui.push_id("c1", |ui| {
                        egui::CollapsingHeader::new("example 1")
                            .id_salt("c1")
                            .default_open(true)
                            .show(ui, |ui| ui.label("visible"));
                    });
                } else {
                    assert!(group.child_active(ui));
                    assert!(!group.header(ui, false));
                }
            });
        });
    }
}

#[test]
fn group_toggle_is_a_single_explicit_gesture_and_only_takes_effect_next_pass() {
    let (_, d) = sample();
    let ctx = Context::default();
    let first = groups(&d, None)[0].key;
    let mut pass = 0;
    let mut center = Pos2::ZERO;
    let mut step = |events: Vec<Event>, blocked: bool| {
        let mut hidden = vec![];
        pass += 1;
        let out = ctx.run(
            RawInput {
                events,
                time: Some(f64::from(pass) * 0.08),
                ..Default::default()
            },
            |ctx| {
                hidden.clear();
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        let mut list = Groups {
                            groups: groups(&d, None),
                            blocked,
                            ..Default::default()
                        };
                        for slot in 0..2 {
                            hidden.push(list.hidden(ui, slot));
                        }
                        center = ctx.read_response(first).unwrap().rect.center();
                    });
            },
        );
        assert_eq!(hidden.len(), 2);
        assert_eq!(hidden[0], hidden[1]);
        assert!(out.platform_output.commands.is_empty());
        (hidden[0], center)
    };
    let (closed, p) = step(vec![], false);
    assert!(closed);
    let pointer = |down| {
        vec![
            Event::PointerMoved(p),
            Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: down,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    assert!(step(pointer(true), false).0);
    assert!(step(vec![], true).0);
    assert!(step(pointer(false), false).0);
    assert!(step(pointer(true), false).0);
    assert!(step(pointer(false), false).0);
    assert!(!step(vec![], false).0);
    let enter = |pressed| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    ctx.memory_mut(|m| m.request_focus(first));
    step(vec![], false);
    assert!(
        !step(
            vec![
                Event::Ime(egui::ImeEvent::Preedit("한".into())),
                enter(true),
                enter(false)
            ],
            false
        )
        .0
    );
    assert!(!step(vec![enter(true), enter(false)], false).0);
    assert!(step(vec![], false).0);
}

#[test]
fn implicit_character_boundary_is_not_auto_collapsed() {
    const LIMIT: usize = 64 * 1024;
    let mut c = command(1);
    c["output"] = json!("가".repeat(LIMIT - 1));
    assert!(successful(&c));
    for text in ["x".repeat(LIMIT), "가".repeat(LIMIT), "x".repeat(LIMIT + 1)] {
        c["output"] = Value::String(text);
        assert!(!successful(&c));
    }
}
