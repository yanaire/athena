use super::*;
use crate::locale::{Language, activate};
use egui::{
    Context, Event, Frame, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
};
use serde_json::json;

fn sample(count: usize) -> Value {
    let stamp = "2026-10-01T01:02:03Z";
    let mut detail = json!({
        "thread":{"id":"t","projectId":"p","providerInstanceId":"codex-a","activeProviderThreadId":"pt"},
        "runs":[{"id":"r","threadId":"t","ordinal":1,"rootNodeId":"n","activeAttemptId":"a","providerThreadId":"pt","providerInstanceId":"codex-a","status":"completed","completedAt":stamp}],
        "attempts":[{"id":"a","runId":"r","reason":"initial","attemptOrdinal":1,"rootNodeId":"n","providerInstanceId":"codex-a","providerThreadId":"pt","providerTurnId":"v","status":"completed","completedAt":stamp}],
        "providerSessions":[{"id":"a","driver":"codex","providerInstanceId":"codex-a","status":"stopped"}],
        "nodes":[{"id":"n","threadId":"t","runId":"r","kind":"root_turn","rootNodeId":"n","parentNodeId":null,"providerTurnId":"v","providerThreadId":"pt","status":"completed","completedAt":stamp}],
        "turnItems":[],"subagents":[]
    });
    for i in 1..=count {
        let key = format!("task:{i}");
        let mut agent = json!({"threadId":"t","runId":"r","driver":"codex","providerInstanceId":"codex-a","providerThreadId":"pt",
            "childThreadId":null,"status":"completed","origin":"provider_native","completedAt":stamp,"updatedAt":stamp,
            "title":"Codex","prompt":"Example","result":"완료"});
        let mut item = agent.clone();
        agent["id"] = json!(key);
        agent["parentNodeId"] = json!("n");
        agent["createdBy"] = json!("agent");
        agent["nativeTaskRef"] =
            json!({"driver":"codex","nativeId":format!("receiver:{i}"),"strength":"strong"});
        item["id"] = json!(format!("turn-item:{key}"));
        item["type"] = json!("subagent");
        item["subagentId"] = json!(key);
        item["nodeId"] = json!("n");
        item["providerTurnId"] = Value::Null;
        item["parentItemId"] = Value::Null;
        item["ordinal"] = json!(1_000_000 + i);
        detail["subagents"].as_array_mut().unwrap().push(agent);
        detail["turnItems"].as_array_mut().unwrap().push(item);
    }
    detail
}

fn list(d: &Value, jump: Option<&str>, blocked: bool) -> Groups {
    let target = ThreadTarget {
        env: "env",
        project: "p",
        thread: "t",
        generation: 1,
        shell: &Value::Null,
        detail: d,
        row: &d["thread"],
    };
    Groups {
        groups: super::super::collect(&target, Id::new("scope"), jump),
        agent_lane: Some(lane(
            target.env,
            target.project,
            target.thread,
            &d["thread"],
        )),
        blocked,
        ..Default::default()
    }
}
#[test]
fn only_adjacent_verified_local_children_and_no_partial_mixed_group() {
    let d = sample(3);
    let group = list(&d, Some("turn-item:task:2"), false)
        .groups
        .pop_front()
        .unwrap();
    assert_eq!(group.members.len(), 3);
    assert!(group.reveal);
    for count in [0, 1, 129] {
        assert!(list(&sample(count), None, false).groups.is_empty());
    }
    assert_eq!(list(&sample(128), None, false).groups.len(), 1);
    for (table, key, value) in [
        ("turnItems", "remoteChild", json!({"threadId":"elsewhere"})),
        ("turnItems", "childThreadId", json!("child")),
        ("turnItems", "origin", json!("app_owned")),
        ("turnItems", "driver", json!("claudeAgent")),
        ("turnItems", "id", json!("turn-item:task:2")),
        ("turnItems", "ordinal", json!(1_000_002)),
        ("turnItems", "providerTurnId", json!("v")),
        ("turnItems", "nodeId", json!("other")),
        ("turnItems", "attemptId", json!("other")),
        ("turnItems", "status", json!("failed")),
        ("turnItems", "completedAt", Value::Null),
        ("turnItems", "threadId", json!("other")),
        ("turnItems", "streaming", json!(true)),
        ("turnItems", "failure", json!({})),
        ("turnItems", "context", json!({"guest":{}})),
        ("subagents", "status", json!("interrupted")),
        ("subagents", "status", json!("running")),
        ("subagents", "workflow", json!({})),
        ("subagents", "providerInstanceId", json!("codex-b")),
        ("subagents", "parentNodeId", json!("child")),
        ("subagents", "providerThreadId", json!("other")),
        ("subagents", "runId", json!("other")),
        ("subagents", "title", json!("other")),
        ("subagents", "nativeTaskRef", Value::Null),
        ("runs", "status", json!("running")),
        ("nodes", "runtimeRequestId", json!("pending")),
        ("attempts", "reason", json!("retry")),
        ("providerSessions", "status", json!("running")),
    ] {
        let mut invalid = d.clone();
        invalid[table][0][key] = value;
        assert!(
            list(&invalid, None, false).groups.is_empty(),
            "{table}.{key}"
        );
    }
    for table in [
        "subagents",
        "turnItems",
        "runs",
        "nodes",
        "attempts",
        "providerSessions",
    ] {
        let mut invalid = d.clone();
        invalid[table]
            .as_array_mut()
            .unwrap()
            .push(d[table][0].clone());
        assert!(list(&invalid, None, false).groups.is_empty(), "{table}");
    }
    let mut invalid = d.clone();
    for table in ["turnItems", "subagents"] {
        invalid[table][0]["result"] = json!("X".repeat(32768));
    }
    assert!(list(&invalid, None, false).groups.is_empty());
    let mut duplicate = d.clone();
    duplicate["subagents"][1]["nativeTaskRef"]["nativeId"] = json!("receiver:1");
    assert!(list(&duplicate, None, false).groups.is_empty());
    let mut valid = sample(2);
    for table in ["turnItems", "subagents"] {
        valid[table][1]["result"] = Value::Null;
        valid[table][1]["title"] = json!("");
        valid[table][1]["prompt"] = json!("");
    }
    assert_eq!(list(&valid, None, false).groups.len(), 1);
    let mut split = sample(4);
    split["turnItems"]
        .as_array_mut()
        .unwrap()
        .insert(2, json!({"id":"err","type":"error"}));
    let groups = list(&split, None, false);
    let firsts = groups.groups.iter().map(|g| g.first).collect::<Vec<_>>();
    assert_eq!(firsts, [0, 3]);
}

#[derive(Default)]
struct Paint {
    ids: Vec<Id>,
    after: Option<Id>,
    summary: Option<Pos2>,
    text: Vec<String>,
}
fn draw(
    ctx: &Context,
    d: &Value,
    width: f32,
    events: Vec<Event>,
    blocked: bool,
    jump: Option<&str>,
) -> Paint {
    let mut frame = Paint::default();
    let out = ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
            time: Some(ctx.cumulative_pass_nr() as f64 * 0.10),
            ..Default::default()
        },
        |ctx| {
            frame = Paint::default();
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| {
                    let mut groups = list(d, jump, blocked);
                    let key = groups.groups.front().map(|g| g.key);
                    for (slot, item) in rows(d, "turnItems").iter().enumerate() {
                        if groups.hidden(ui, slot) {
                            continue;
                        }
                        ui.push_id(s(item, "id"), |ui| {
                            Frame::new().inner_margin(12.).show(ui, |ui| {
                                ui.strong(s(item, "title"));
                                let details = ui.collapsing(
                                    crate::locale::tr("Request and result", "요청과 결과"),
                                    |ui| {
                                        ui.label(s(item, "result"));
                                    },
                                );
                                frame.ids.push(details.header_response.id);
                                groups.observe_agent(ui, item, &details.header_response);
                            });
                        });
                    }
                    frame.after = Some(ui.button("after").id);
                    frame.summary = key
                        .and_then(|id| ctx.read_response(id))
                        .map(|r| r.rect.center());
                });
        },
    );
    assert!(out.platform_output.commands.is_empty());
    for shape in out.shapes {
        if let Shape::Text(t) = shape.shape {
            frame.text.push(t.galley.text().to_owned());
        }
    }
    frame
}

fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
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

#[test]
fn same_rows_and_tab_ids_after_english_or_korean_toggle_and_jump() {
    for (language, label) in [
        (Language::English, "2 subagents · 2 done"),
        (Language::Korean, "하위 작업 2개 · 완료 2개"),
    ] {
        activate(language);
        let d = sample(2);
        let ctx = Context::default();
        let closed = draw(&ctx, &d, 420., vec![], false, None);
        assert!(closed.ids.is_empty() && closed.text.iter().any(|t| t == label));
        let raw = draw(&Context::default(), &d, 70., vec![], false, None);
        assert_eq!(raw.ids.len(), 2);
        assert_eq!(raw.after, closed.after);
        let p = closed.summary.unwrap();
        draw(&ctx, &d, 420., pointer(p, true), false, None);
        assert!(
            draw(&ctx, &d, 420., pointer(p, false), false, None)
                .ids
                .is_empty()
        );
        let expanded = draw(&ctx, &d, 420., vec![], false, None);
        assert_eq!(expanded.ids, raw.ids);
        assert_eq!(expanded.after, raw.after);
        let revealed = draw(
            &Context::default(),
            &d,
            420.,
            vec![],
            true,
            Some("turn-item:task:2"),
        );
        assert_eq!(revealed.ids, raw.ids);
    }
    activate(Language::English);
}

#[test]
fn existing_detail_focus_and_visibility_win_over_auto_collapse() {
    let ctx = Context::default();
    let d = sample(2);
    let mut active = d.clone();
    active["runs"][0]["status"] = json!("running");
    let raw = draw(&ctx, &active, 420., vec![], false, None);
    let id = raw.ids[0];
    ctx.memory_mut(|m| m.request_focus(id));
    let now = draw(&ctx, &d, 420., vec![], false, None);
    assert_eq!(now.ids, raw.ids);
    assert!(!now.text.iter().any(|t| t.contains("subagents")));
    ctx.memory_mut(|m| m.surrender_focus(id));
    let expanded = draw(&ctx, &d, 420., vec![], false, None);
    assert_eq!(expanded.ids, raw.ids);
    activate(Language::Korean);
    assert_eq!(draw(&ctx, &d, 420., vec![], false, None).ids.len(), 2);
    activate(Language::English);
}

#[test]
fn no_release_or_ime_can_activate_a_covered_header() {
    let ctx = Context::default();
    let d = sample(2);
    let p = draw(&ctx, &d, 420., vec![], false, None).summary.unwrap();
    draw(&ctx, &d, 420., pointer(p, true), false, None);
    draw(&ctx, &d, 420., vec![], true, None);
    draw(&ctx, &d, 420., pointer(p, false), false, None);
    assert!(draw(&ctx, &d, 420., vec![], false, None).ids.is_empty());
    let key = list(&d, None, false).groups[0].key;
    let enter = |pressed| Event::Key {
        key: Key::Enter,
        pressed,
        modifiers: Modifiers::NONE,
        physical_key: None,
        repeat: false,
    };
    ctx.memory_mut(|m| m.request_focus(key));
    draw(&ctx, &d, 420., vec![], false, None);
    draw(
        &ctx,
        &d,
        420.,
        vec![
            Event::Ime(egui::ImeEvent::Preedit("ㅎ".into())),
            enter(true),
            enter(false),
        ],
        false,
        None,
    );
    assert!(draw(&ctx, &d, 420., vec![], false, None).ids.is_empty());
    draw(&ctx, &d, 420., vec![enter(true), enter(false)], false, None);
    assert_eq!(draw(&ctx, &d, 420., vec![], false, None).ids.len(), 2);
}
