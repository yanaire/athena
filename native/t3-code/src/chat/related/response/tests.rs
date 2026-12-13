use super::*;
use egui::{Context, Event, Modifiers, Pos2, RawInput, Shape, vec2};

fn fixture() -> Value {
    json!({
      "thread":{"id":"thread"},
      "turnItems":[{"id":"item","threadId":"thread","runId":"run","messageId":"message","updatedAt":"finished","type":"assistant_message","status":"completed","text":"Example","streaming":false,"providerThreadId":"pt"}],
      "runs":[{"id":"run","threadId":"thread","status":"completed","completedAt":"finished","ordinal":1,"providerInstanceId":"work","modelSelection":{"instanceId":"work"},"providerThreadId":"pt"}],
      "providerThreads":[{"id":"pt","driver":"codex","appThreadId":"thread","providerInstanceId":"work","providerSessionId":"s"}],
      "providerSessions":[{"id":"s","driver":"codex","providerInstanceId":"work","status":"stopped","capabilities":{"context":{"supportsFullThreadHandoff":true}}}]
    })
}

#[test]
fn only_the_exact_owned_completed_response_can_fork() {
    let resolve = |d: &Value| point(d, "item", "work", "codex");
    let original = fixture();
    assert!(resolve(&original).is_some());
    assert!(point(&original, "item", "home", "codex").is_none());
    assert!(point(&original, "item", "work", "other").is_none());
    for (path, value) in [
        ("/turnItems/0/status", json!("interrupted")),
        ("/turnItems/0/threadId", json!("other")),
        ("/turnItems/0/runId", Value::Null),
        ("/turnItems/0/messageId", json!(" ")),
        ("/turnItems/0/streaming", json!(true)),
        ("/runs/0/status", json!("failed")),
        ("/runs/0/status", json!("waiting")),
        ("/runs/0/completedAt", Value::Null),
        ("/runs/0/threadId", json!("other")),
        ("/providerThreads/0/providerInstanceId", json!("home")),
        ("/providerSessions/0/providerInstanceId", json!("home")),
        ("/providerSessions/0/capabilities", Value::Null),
        (
            "/providerSessions/0/capabilities/context/supportsFullThreadHandoff",
            json!(false),
        ),
    ] {
        let mut d = original.clone();
        *d.pointer_mut(path).unwrap() = value;
        assert!(resolve(&d).is_none(), "{path}");
    }
    for list in ["turnItems", "runs", "providerThreads", "providerSessions"] {
        let mut d = original.clone();
        d[list] = json!([original[list][0], original[list][0]]);
        assert!(resolve(&d).is_none(), "{list}");
    }
    let mut d = original.clone();
    d["providerSessions"][0]["capabilities"] = json!({"threads":{"canForkThread":true,"canForkFromTurn":true},"identity":{"nativeThreadIds":"strong"}});
    assert!(resolve(&d).is_some());
    d["providerSessions"][0]["capabilities"]["identity"]["nativeThreadIds"] = json!("weak");
    assert!(resolve(&d).is_none());
    d["turnItems"][0]["providerThreadId"] = Value::Null;
    d["runs"][0]["providerThreadId"] = Value::Null;
    assert!(resolve(&d).is_some());
}

fn gesture(p: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn a_menu_cannot_retarget_a_press_or_reuse_an_earlier_visit() {
    for change in [false, true] {
        let ctx = Context::default();
        let a = Id::new("a");
        let b = Id::new("b");
        let draw = |owner: Id, events: Vec<Event>| {
            let mut chosen = None;
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 160.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| chosen = pick(ui, Some(owner)));
                },
            );
            let p = out.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.pos + t.galley.size() / 2.),
                _ => None,
            });
            (chosen, p)
        };
        let p = draw(a, vec![]).1.unwrap();
        assert_eq!(
            draw(a, vec![Event::PointerMoved(p), gesture(p, true)]).0,
            None
        );
        if change {
            assert_eq!(draw(b, vec![Event::PointerMoved(p)]).0, None);
        }
        assert_eq!(draw(a, vec![gesture(p, false)]).0, (!change).then_some(a));
        assert_eq!(draw(a, vec![]).0, None);
    }
}
