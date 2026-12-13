//! Exercise confirmation ownership through the real controls, with no RPC or filesystem.
use super::*;
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Shape};

fn owner(generation: u64) -> DeleteVisit {
    DeleteVisit {
        generation,
        environment: "one".into(),
        project: "project".into(),
        root: "/workspace".into(),
        thread: "active".into(),
        cwd: "/workspace".into(),
        archived: false,
        clock: (1, 1),
    }
}

fn armed() -> Option<Deletion> {
    Some(Deletion {
        visit: owner(7),
        target: Target::Definition,
        name: "검토.ts".into(),
        input: "first".into(),
    })
}

#[test]
fn edits_and_new_visits_drop_confirmation_instead_of_retargeting_it() {
    for (visit, target, name, input, allowed) in [
        (
            owner(7),
            Target::Definition,
            Some("second.ts"),
            "first",
            true,
        ),
        (owner(7), Target::Definition, None, "first", true),
        (
            owner(7),
            Target::Definition,
            Some("검토.ts"),
            "second",
            true,
        ),
        (owner(7), Target::Store, Some("검토.ts"), "first", true),
        (owner(8), Target::Definition, Some("검토.ts"), "first", true),
        (
            DeleteVisit {
                clock: (1, 2),
                ..owner(7)
            },
            Target::Definition,
            Some("검토.ts"),
            "first",
            true,
        ),
        (
            owner(7),
            Target::Definition,
            Some("검토.ts"),
            "first",
            false,
        ),
    ] {
        let mut pending = armed();
        let mut args = Some((visit, target));
        let _ = Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some((visit, target)) = args.take() {
                    let action =
                        delete_controls(ui, &mut pending, visit, target, name, input, allowed);
                    assert_eq!(action, None);
                }
            });
        });
        assert!(pending.is_none());
    }
}

#[test]
fn confirming_consumes_only_the_original_store_key_once() {
    let mut pending = None;
    let mut issued = vec![];
    let ctx = Context::default();
    let mut draw = |events: Vec<Event>| {
        ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if let Some(key) = delete_controls(
                        ui,
                        &mut pending,
                        owner(7),
                        Target::Store,
                        Some("키 A"),
                        "{}",
                        true,
                    ) {
                        issued.push(key);
                    }
                });
            },
        )
    };
    let mut click = |label: &str| {
        let pos: Pos2 = draw(vec![])
            .shapes
            .into_iter()
            .find_map(|paint| {
                if let Shape::Text(text) = paint.shape
                    && text.galley.text() == label
                {
                    return Some(text.pos + text.galley.rect.center().to_vec2());
                }
                None
            })
            .unwrap();
        for pressed in [true, false] {
            draw(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
    };
    click(tr("Delete", "삭제"));
    click(tr("Confirm key deletion", "키 삭제 확인"));
    assert!(pending.is_none());
    assert_eq!(issued, ["키 A"]);
}
