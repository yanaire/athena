use super::*;
use egui::{Context, Modifiers, Pos2, RawInput, Shape};
use serde_json::json;

fn child(id: &str, day: u8) -> Value {
    json!({"id":id,"projectId":"p","archivedAt":null,"deletedAt":null,"title":"Same title",
        "createdAt":format!("2026-12-{day:02}T01:00:00Z"),"updatedAt":"2026-12-09T03:00:00Z",
        "forkedFrom":{"type":"run","threadId":"origin","runId":"r"},
        "lineage":{"relationshipToParent":"fork","rootThreadId":"root","parentThreadId":"origin","sideChat":false}})
}

fn ids(threads: &[Value]) -> Vec<String> {
    let shell = json!({"threads":threads});
    let current = json!({"lineage":{"rootThreadId":"root","parentThreadId":"previous"}});
    let target = ThreadTarget {
        env: "local",
        project: "p",
        generation: 4,
        thread: "origin",
        shell: &shell,
        detail: &Value::Null,
        row: &current,
    };
    children(&target)
        .iter()
        .map(|r| s(r, "id").to_owned())
        .collect()
}

#[test]
fn direct_forks_only_in_creation_order_and_distinct_despite_equal_titles() {
    let mut legacy = child("b", 3);
    legacy["forkedFrom"] = Value::Null;
    let mut rows = vec![child("older", 1), legacy, child("a", 3), child("latest", 4)];
    assert_eq!(ids(&rows), ["latest", "a", "b", "older"]);
    rows.reverse();
    rows.push(child("a", 5));
    assert_eq!(ids(&rows), ["latest", "b", "older"]);
}

#[test]
fn reject_other_relationships_conflicting_parents_and_ambiguous_owners() {
    for key in ["root", "previous", "origin", "", " trailing "] {
        assert!(ids(&[child(key, 2)]).is_empty());
    }
    for (path, other) in [
        ("/projectId", json!("other")),
        ("/lineage/sideChat", json!(true)),
        ("/lineage/parentThreadId", json!("sibling")),
        ("/lineage/rootThreadId", json!("x")),
        ("/lineage/relationshipToParent", json!("subagent")),
        ("/forkedFrom/threadId", json!("another")),
        ("/forkedFrom/runId", json!(" ")),
        ("/deletedAt", json!("gone")),
        ("/archivedAt", json!("old")),
    ] {
        let mut row = child("x", 2);
        *row.pointer_mut(path).unwrap() = other;
        assert!(ids(&[row]).is_empty(), "{path}");
    }
    for key in [
        "environmentId",
        "handoff",
        "guestShare",
        "linkOrigin",
        "delegatedFrom",
        "workflowRun",
        "pendingRuntimeRequest",
    ] {
        let mut row = child("id", 2);
        row[key] = json!("other");
        assert!(ids(&[row]).is_empty(), "{key}");
    }
}

fn click(pos: Pos2, pressed: bool) -> Vec<Event> {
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
fn late_or_mixed_release_never_opens_a_replacement_in_the_same_position() {
    let ctx = Context::default();
    let list = [child("a", 2), child("b", 1)];
    let draw = |visit: u8, events| {
        let mut choice = None;
        let out = ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 240.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    choice = pick(ui, Id::new(visit), &[&list[0], &list[1]]);
                });
            },
        );
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().starts_with("2. ") => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()).center())
                }
                _ => None,
            })
            .unwrap();
        assert!(out.platform_output.commands.is_empty());
        (choice, pos)
    };
    let pos = draw(0, vec![]).1;
    assert!(draw(0, click(pos, true)).0.is_none());
    assert_eq!(draw(0, click(pos, false)).0.as_deref(), Some("b"));
    draw(0, click(pos, true));
    draw(1, vec![]);
    assert!(draw(0, click(pos, false)).0.is_none());
    draw(0, click(pos, true));
    let mut events = click(pos, false);
    events.push(Event::Ime(egui::ImeEvent::Commit("문".into())));
    assert!(draw(0, events).0.is_none());
}
