use super::*;

fn row(d: &mut Value, id: &str, ordinal: u64, pos: Option<u64>) {
    let message = format!("m-{id}");
    d["runs"].as_array_mut().unwrap().push(json!({
            "id":id,"threadId":"t","queuePosition":pos,"ordinal":ordinal,"userMessageId":message,
            "completedAt":null,"status":"queued","queueHeld":true
    }));
    d["messages"].as_array_mut().unwrap().push(json!({
            "id":message,"threadId":"t","runId":id,"text":format!("한글 {id}"),"streaming":false,
            "updatedAt":"v1","role":"user","createdBy":"user"
    }));
}

fn queued() -> Value {
    let mut d = json!({"runs":[],"messages":[]});
    row(&mut d, "last", 4, Some(7));
    row(&mut d, "first", 3, Some(1));
    d
}

fn stamp(d: &Value) -> Option<Id> {
    let mut tail = Tail::default();
    for r in rows(d, "runs") {
        tail.observe(
            r,
            rows(d, "messages")
                .iter()
                .find(|m| m["id"] == r["userMessageId"]),
        );
    }
    tail.stamp(Some(Id::new("scope")), "t")
}

#[test]
fn sorts_the_user_queue_without_touching_held_preparation_or_automatic_rows() {
    let mut d = queued();
    let key = stamp(&d).unwrap();
    for marker in ["notification", "delegatedCompletion"] {
        row(&mut d, marker, 99, Some(99));
        d["messages"].as_array_mut().unwrap().last_mut().unwrap()[marker] = json!({});
    }
    row(&mut d, "held", 100, None);
    d["runs"][4]["status"] = json!("preparing");
    let owner = Id::new("scope");
    assert_eq!(stamp(&d), Some(key));
    assert_eq!(
        confirmed(&d, "t", owner, key),
        Some(("last".into(), "한글 last".into()))
    );
    row(&mut d, "tie", 7, None);
    assert_eq!(
        confirmed(&d, "t", owner, stamp(&d).unwrap()).unwrap().0,
        "tie"
    );
    row(&mut d, "stable-last", 7, None);
    assert_eq!(
        confirmed(&d, "t", owner, stamp(&d).unwrap()).unwrap().0,
        "stable-last"
    );
    assert!(confirmed(&d, "t", owner, key).is_none());
}

#[test]
fn never_falls_back_to_an_older_row_for_a_guest_missing_or_ambiguous_tail() {
    let original = queued();
    let wanted = stamp(&original).unwrap();
    for (object, key, value) in [
        ("messages", "context", json!({"guest":{}})),
        ("messages", "role", json!("assistant")),
        ("messages", "createdBy", json!("agent")),
        ("messages", "runId", json!("other")),
        ("messages", "id", Value::Null),
        ("messages", "streaming", json!(true)),
        ("runs", "threadId", json!("other")),
        ("runs", "completedAt", json!("closed")),
        ("runs", "ordinal", json!("?")),
        ("runs", "queuePosition", json!(-1)),
    ] {
        let mut d = original.clone();
        d[object][0][key] = value;
        assert!(stamp(&d).is_none(), "{object}.{key}");
    }
    for kind in ["runs", "messages"] {
        let mut d = original.clone();
        d[kind]
            .as_array_mut()
            .unwrap()
            .push(original[kind][0].clone());
        assert!(confirmed(&d, "t", Id::new("scope"), wanted).is_none());
    }
    assert!(confirmed(&original, "other", Id::new("scope"), wanted).is_none());
    assert!(confirmed(&original, "t", Id::new("other"), wanted).is_none());
    let mut changed = original;
    changed["messages"][0]["updatedAt"] = json!("v2");
    assert!(confirmed(&changed, "t", Id::new("scope"), wanted).is_none());
}

#[test]
fn only_a_fresh_press_after_a_visible_queue_can_open_one_editor() {
    let key = Id::new(5);
    let mut input = EditShortcut::default();
    assert!(!input.request(1, false));
    input.observe(1, Some(key));
    assert!(input.request(2, true));
    assert_eq!(input.take(2), None);
    input.observe(2, Some(key));
    assert!(input.request(3, false));
    assert_eq!(input.take(3), Some(key));
    assert_eq!(input.take(3), None);
    input.observe(3, Some(key));
    assert!(input.request(4, false));
    assert_eq!(input.take(5), None);
    assert!(!input.request(5, false));
    input.observe(5, None);
    assert!(!input.request(6, false));
}

#[test]
fn requires_the_composer_focus_and_both_ends_at_zero() {
    use egui::text::{CCursor, CCursorRange};
    let ctx = Context::default();
    let id = composer_id("t");
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        ctx.memory_mut(|m| m.request_focus(id));
        for (a, b, allow) in [(0, 0, true), (1, 0, false), (0, 1, false), (1, 1, false)] {
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
            state.store(ctx, id);
            assert_eq!(at_start(ctx, id), allow);
            assert!(!at_start(ctx, composer_id("other")));
        }
    });
}
