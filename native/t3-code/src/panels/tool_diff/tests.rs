use super::*;
use egui::{Modifiers, Pos2, RawInput, Rect, Shape};

fn snapshot() -> Value {
    json!({"thread":{"id":"thread","providerInstanceId":"work"},
    "runs":[{"id":"job","threadId":"thread","providerInstanceId":"work","status":"completed"}],
    "turnItems":[{"id":"a","threadId":"thread","runId":"job","type":"file_change","status":"completed","updatedAt":"1","fileName":"same.rs","diffStr":"-old\n+new"},
    {"id":"b","threadId":"thread","runId":"job","type":"file_change","status":"completed","updatedAt":"1","fileName":"same.rs","oldStr":"before","newStr":"after"}]})
}
fn source(detail: &Value) -> Source<'_> {
    Source {
        scope: Id::new("fixture"),
        target: crate::app::ThreadTarget {
            env: "env",
            project: "project",
            thread: "thread",
            generation: 1,
            shell: &Value::Null,
            detail,
            row: &detail["thread"],
        },
    }
}
#[test]
fn a_tool_call_is_not_a_path_or_another_revision() {
    let mut v = snapshot();
    let first = source(&v).key(&v["turnItems"][0]).unwrap();
    let second = source(&v).key(&v["turnItems"][1]).unwrap();
    assert_ne!(first, second);
    assert_eq!(source(&v).resolve(second).unwrap()["newStr"], "after");
    for (path, value) in [
        ("/turnItems/0/status", json!("running")),
        ("/turnItems/0/threadId", json!("other")),
        ("/turnItems/0/updatedAt", json!("2")),
        ("/turnItems/0/id", json!("")),
        ("/turnItems/0/diffStr", json!("")),
        ("/turnItems/1/id", json!("a")),
        ("/runs/0/providerInstanceId", json!("other")),
        ("/runs/0/threadId", json!("other")),
    ] {
        let mut test = v.clone();
        *test.pointer_mut(path).unwrap() = value;
        assert!(source(&test).resolve(first).is_none(), "{path}");
    }
    v["turnItems"][0]["oldStr"] = json!("not-in-inline");
    v["turnItems"][0]["diffStr"] = json!("");
    assert!(source(&v).resolve(first).is_none());
    v["runs"] = json!([v["runs"][0], v["runs"][0]]);
    assert!(source(&v).resolve(second).is_none());
}
fn press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        pressed,
        modifiers: Modifiers::NONE,
        button: PointerButton::Primary,
    }
}

#[test]
fn one_action_for_a_stable_press_only() {
    for changed in [false, true] {
        let ctx = Context::default();
        let draw = |key, events| {
            let mut chosen = None;
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 260.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| chosen = click(ui, Some(key)));
                },
            );
            assert!(out.platform_output.commands.is_empty());
            let point = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.pos + t.galley.size() / 2.),
                    _ => None,
                })
                .unwrap();
            (point, chosen)
        };
        let a = Id::new(1);
        let p = draw(a, vec![]).0;
        assert!(
            draw(a, vec![Event::PointerMoved(p), press(p, true)])
                .1
                .is_none()
        );
        if changed {
            assert!(draw(Id::new(2), vec![]).1.is_none());
        }
        assert_eq!(draw(a, vec![press(p, false)]).1, (!changed).then_some(a));
        assert!(draw(a, vec![]).1.is_none());
    }
}
