use super::{json, pending_input};

#[test]
fn pending_input_blocks_old_composer_focus_even_before_a_card_arrives() {
    for kind in ["approval_request", "user_input_request"] {
        let mut detail = json!({
            "runs":[{"status":"waiting","completedAt":null}],
            "runtimeRequests":[{"id":"old","status":"resolved"},{"id":"q","status":"pending"}],
            "turnItems":[{"id":"old","type":kind,"completedAt":"then"}]
        });
        let missing = pending_input(&detail);
        assert!(missing.blocks_send && missing.card.is_none());

        detail["turnItems"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"q","type":kind,"completedAt":null}));
        let ready = pending_input(&detail);
        assert!(ready.blocks_send);
        assert_eq!(ready.card.unwrap()["id"], "q");

        for status in ["resolved", "cancelled"] {
            detail["runtimeRequests"][1]["status"] = json!(status);
            detail["turnItems"][1]["completedAt"] = json!("now");
            let done = pending_input(&detail);
            assert!(!done.blocks_send && done.card.is_none());
        }
    }
}

#[test]
fn pending_private_input_outlives_the_previous_approval_but_not_its_own_resolution() {
    let mut detail = json!({
        "runtimeRequests":[{"id":"approval","status":"pending"}],
        "turnItems":[{"id":"ask","type":"secret_request","secretStatus":"pending","completedAt":null},
                     {"id":"approval","type":"approval_request"}]
    });
    assert_eq!(pending_input(&detail).card.unwrap()["id"], "approval");
    detail["runtimeRequests"][0]["status"] = json!("resolved");
    let private = pending_input(&detail);
    assert!(private.blocks_send);
    assert_eq!(private.card.unwrap()["id"], "ask");
    for status in ["saved", "declined", "cancelled"] {
        detail["turnItems"][0]["secretStatus"] = json!(status);
        assert!(!pending_input(&detail).blocks_send);
    }
    detail["turnItems"][0]["secretStatus"] = json!("pending");
    detail["turnItems"][0]["completedAt"] = json!("now");
    assert!(!pending_input(&detail).blocks_send);
}

#[test]
fn an_ordinary_queue_or_link_card_does_not_require_a_composer_reply() {
    let detail = json!({
        "runs":[{"status":"running","completedAt":null},{"status":"queued","queueHeld":true}],
        "turnItems":[{"type":"link_request","linkStatus":"pending","completedAt":null}]
    });
    let state = pending_input(&detail);
    assert!(!state.blocks_send && state.card.is_none());
}

#[test]
fn a_shell_first_request_is_blocking_except_for_a_verified_inline_link() {
    let mut shell = json!({"pendingRuntimeRequest":{"id":"q","kind":"user_input","userOnly":true}});
    let link = json!({"id":"q","type":"link_request","linkStatus":"pending"});
    assert!(super::prompt_pending(&shell, &json!({})));
    assert!(super::prompt_pending(
        &shell,
        &json!({"turnItems":[link,link]})
    ));
    let detail = json!({"turnItems":[link]});
    assert!(!super::prompt_pending(&shell, &detail));
    shell["pendingRuntimeRequest"]["id"] = json!("new-secret");
    assert!(super::prompt_pending(&shell, &detail));
    shell["pendingRuntimeRequest"] = json!({"id":"q","kind":"approval"});
    assert!(super::prompt_pending(&shell, &detail));
    shell["pendingRuntimeRequest"] = json!(null);
    assert!(!super::prompt_pending(&shell, &detail));
    assert!(super::prompt_pending(
        &shell,
        &json!({"runtimeRequests":[{"id":"still","status":"pending"}]})
    ));
}

#[test]
fn an_unrecognized_mode_never_claims_supervised_permissions() {
    let names = [
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access",
    ];
    for k in names {
        assert!(super::known_mode_label(k).is_some());
    }
    for k in ["", "?", "future", "full", "Auto"] {
        assert!(super::known_mode_label(k).is_none());
        assert_ne!(super::mode_label(k), super::mode_label("approval-required"));
    }
}

#[test]
fn newly_covered_cards_ignore_released_clicks_and_keep_the_unfinished_input() {
    use crate::locale::{Language, activate};
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
    use std::collections::HashMap;
    activate(Language::English);
    for (request, action, hint) in [
        (
            json!({"type":"approval_request","id":"approval","options":[{"decision":"accept"}]}),
            "Approve",
            None,
        ),
        (
            json!({"type":"user_input_request","id":"ask","questions":[{"id":"q","question":"Example"}]}),
            "Submit answer",
            Some("Type your answer"),
        ),
        (
            json!({"type":"secret_request","id":"private","placeholder":"Example field"}),
            "Share reference",
            Some("Example field"),
        ),
    ] {
        let ctx = Context::default();
        let mut answers = super::Answers::default();
        let mut frame = |covered, events: Vec<Event>| {
            let mut answer = None;
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 440.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        answer = super::pending_card(
                            ui,
                            &mut answers,
                            &request,
                            &json!({}),
                            true,
                            covered,
                        );
                    });
                    if covered {
                        egui::Modal::new(egui::Id::new("preferences"))
                            .show(ctx, |ui| ui.label("Fixture"));
                    }
                },
            );
            let mut labels = HashMap::new();
            for shape in output.shapes {
                if let Shape::Text(t) = shape.shape {
                    labels.insert(
                        t.galley.text().to_string(),
                        t.pos + t.galley.rect.center().to_vec2(),
                    );
                }
            }
            (answer, labels)
        };
        let tap = |pos, pressed| {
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
        frame(false, vec![]);
        let (_, screen) = frame(false, vec![]);
        if let Some(placeholder) = hint {
            let pos = screen[placeholder];
            frame(false, tap(pos, true));
            frame(false, tap(pos, false));
            frame(false, vec![Event::Text("sample".into())]);
            let prior = ctx.memory(|m| m.focused()).unwrap();
            assert!(frame(true, vec![Event::Text("dialog".into())]).0.is_none());
            assert_ne!(ctx.memory(|m| m.focused()), Some(prior));
            frame(false, vec![]);
        }
        let pos = frame(false, vec![]).1[action];
        assert!(frame(false, tap(pos, true)).0.is_none());
        assert!(frame(true, tap(pos, false)).0.is_none());
        frame(false, vec![]);
        frame(false, vec![]);
        assert!(frame(false, tap(pos, true)).0.is_none());
        let answer = frame(false, tap(pos, false)).0.unwrap();
        match action {
            "Approve" => assert_eq!(answer["decision"], "accept"),
            "Submit answer" => assert_eq!(answer["answers"]["q"], "sample"),
            _ => assert!(answer["secret"] == "sample"),
        }
    }
}
