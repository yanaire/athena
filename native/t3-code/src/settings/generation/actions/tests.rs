use super::*;
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput};

#[derive(Default)]
struct Fixture {
    ctx: Context,
    actions: Actions,
    center: Pos2,
    access: u64,
}

impl Fixture {
    fn draw(&mut self, events: Vec<Event>) -> bool {
        let mut clicked = false;
        let _ = self.ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    self.actions.begin(ui, 7, (1, self.access), true);
                    let button = ui.button("Test");
                    self.center = button.rect.center();
                    clicked |= self.actions.clicked(button);
                });
            },
        );
        clicked
    }

    fn pointer(&mut self, pressed: bool, mixed: bool) -> bool {
        let mut events = vec![Event::PointerMoved(self.center)];
        if mixed {
            events.push(Event::Text("A".into()));
        }
        events.push(Event::PointerButton {
            pos: self.center,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        self.draw(events)
    }
}

#[test]
fn a_new_target_or_pass_gap_cannot_inherit_an_unreleased_action() {
    for change in 0..5 {
        let mut f = Fixture::default();
        assert!(!f.draw(vec![]));
        assert!(!f.pointer(true, false));
        match change {
            0 => f.actions.retire(),
            1 => f.actions.edited(),
            2 => f.access += 1,
            3 => {
                let _ = f.ctx.run(RawInput::default(), |_| {});
            }
            _ => {}
        }
        assert!(!f.pointer(false, change == 4));
        assert!(!f.pointer(true, false));
        assert!(f.pointer(false, false));
    }
}

#[test]
fn even_identical_refresh_cancels_a_pending_removal_but_keeps_the_editor() {
    let mut writing = Writing {
        edit: Some(Editor::open("demo", &json!({"kind":"openaiCompatible"}))),
        ..Default::default()
    };
    let edit = writing.edit.as_mut().unwrap();
    edit.remove = true;
    edit.actions.pressed = Some(egui::Id::new(1));
    writing.retire_actions();
    let edit = writing.edit.as_ref().unwrap();
    assert!(!edit.remove);
    assert!(edit.actions.pressed.is_none());
    assert_eq!(edit.slug, "demo");
}
