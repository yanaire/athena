use super::*;
use egui::{Context, Event, Frame, Modifiers, Pos2, RawInput, Rect, Shape, pos2, vec2};

#[test]
fn only_finished_records_with_their_original_output() {
    let item = json!({"status":"failed"});
    assert!(eligible(&item, "로그"));
    assert!(eligible(&item, &"한".repeat(65535)));
    assert!(!eligible(&item, &"한".repeat(65536)));
    assert!(!eligible(&item, "text\n… output truncated for transport"));
    assert!(!eligible(&item, ""));
    for status in ["running", "pending", "interrupted", "unknown"] {
        assert!(!eligible(&json!({"status":status}), "output"));
    }
    for key in ["streaming", "truncated", "detailOmitted", "outputOmitted"] {
        let mut blocked = item.clone();
        blocked[key] = json!(true);
        assert!(!eligible(&blocked, "output"));
    }
}

#[test]
fn scoped_to_one_revision_in_one_live_visit() {
    let thread = json!({"id":"thread","projectId":"project"});
    let shell = json!({"projects":[{"id":"project","workspaceRoot":"sample"}],"threads":[thread]});
    let row =
        json!({"id":"id","threadId":"thread","runId":"run","completedAt":"done","updatedAt":"one"});
    let key = |items: Vec<Value>, generation, clock, provider: &str| {
        let detail = json!({"thread":thread,"turnItems":items});
        let target = crate::app::ThreadTarget {
            env: "env",
            project: "project",
            thread: "thread",
            shell: &shell,
            row: &thread,
            detail: &detail,
            generation,
        };
        owner(&target, &detail["turnItems"][0], clock, provider)
    };
    let one = key(vec![row.clone()], 1, (1, 0), "a").unwrap();
    for different in [
        key(vec![row.clone()], 2, (1, 0), "a"),
        key(vec![row.clone()], 1, (1, 1), "a"),
        key(vec![row.clone()], 1, (1, 0), "b"),
    ] {
        assert_ne!(different.unwrap(), one);
    }
    assert!(key(vec![row.clone(), row.clone()], 1, (1, 0), "a").is_none());
    for prop in [
        "threadId",
        "environmentId",
        "projectId",
        "sourceThreadId",
        "updatedAt",
        "runId",
    ] {
        let mut other = row.clone();
        other[prop] = json!("other");
        assert_ne!(key(vec![other], 1, (1, 0), "a"), Some(one));
    }
}

fn wheel(n: usize) -> Vec<Event> {
    let mut events = vec![Event::PointerMoved(pos2(65., 92.))];
    events.extend((0..n).map(|_| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0., -4.),
        modifiers: Modifiers::NONE,
    }));
    events
}

#[test]
fn scroll_inside_first_then_hand_the_wheel_back_to_the_timeline() {
    let ctx = Context::default();
    let text = "한글 line 12\r\n".repeat(60);
    let item = json!({"status":"completed","output":text});
    let draw = |key, events| {
        let mut offset = 0.;
        let result = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(440., 510.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        offset = ScrollArea::vertical()
                            .show(ui, |ui| {
                                ui.add_space(30.);
                                let top = ui.cursor().top();
                                let id = ui.next_auto_id();
                                render(ui, &item, || Some(Id::new(key)));
                                assert!(
                                    (ui.cursor().top()
                                        - top
                                        - ui.spacing().item_spacing.y
                                        - HEIGHT)
                                        .abs()
                                        < 1.
                                );
                                assert_ne!(id, ui.next_auto_id());
                                ui.add_space(540.);
                            })
                            .state
                            .offset
                            .y;
                    });
            },
        );
        assert!(result.platform_output.commands.is_empty());
        let mut labels = result.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.pos.y),
            _ => None,
        });
        let y = labels.next().unwrap();
        assert!(labels.next().is_none());
        (offset, y)
    };
    let start = draw(1, vec![]);
    assert_eq!(draw(1, wheel(16)).0, 0.);
    assert!(draw(1, vec![]).1 < start.1 - 48.);
    assert_eq!(draw(2, vec![]), start);
    assert_eq!(draw(1, vec![]), start);
    assert_eq!(draw(1, wheel(400)).0, 0.);
    assert!(draw(1, wheel(8)).0 > 0.);
}
