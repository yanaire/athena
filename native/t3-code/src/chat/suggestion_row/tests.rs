use super::*;
use egui::{CentralPanel, Context, ImeEvent, Modifiers, Pos2, RawInput};

fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn key(key: Key) -> Vec<Event> {
    [true, false]
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .into()
}

// The offers intentionally have the same text, layout and hit targets.
struct Offer {
    ctx: Context,
    buttons: [Response; 2],
}
impl Offer {
    fn shown() -> Self {
        let ctx = Context::default();
        let mut buttons = None;
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let (id, _) = sample(ui, Id::new(1_u32), false);
                buttons = Some(controls(ui, id, "Next task"));
            });
        });
        Self {
            ctx,
            buttons: buttons.unwrap(),
        }
    }

    fn frame(&self, owner: u32, events: Vec<Event>) -> Option<Decision> {
        let mut decision = None;
        let _ = self.ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    decision = show(ui, Id::new("composer"), Id::new(owner), "Next task", false);
                });
            },
        );
        decision
    }
}

#[test]
fn only_the_continuously_displayed_offer_owns_either_button() {
    for (i, wanted) in [Decision::Accept, Decision::Dismiss]
        .into_iter()
        .enumerate()
    {
        for (middle, last) in [(1, 1), (1, 2), (2, 1)] {
            let h = Offer::shown();
            let pos = h.buttons[i].interact_rect.center();
            assert_eq!(h.frame(1, pointer(pos, true)), None);
            assert_eq!(h.frame(middle, vec![]), None);
            assert_eq!(
                h.frame(last, pointer(pos, false)),
                (middle == 1 && last == 1).then_some(wanted)
            );
        }
    }
}

#[test]
fn ignore_mixed_and_ime_events_without_losing_plain_keyboard_activation() {
    for (i, wanted) in [Decision::Accept, Decision::Dismiss]
        .into_iter()
        .enumerate()
    {
        let h = Offer::shown();
        let p = h.buttons[i].interact_rect.center();
        for noise in [
            key(Key::Enter),
            key(Key::Tab),
            vec![Event::Ime(ImeEvent::Commit("한".into()))],
            vec![Event::Text("typed".into())],
        ] {
            assert_eq!(h.frame(1, pointer(p, true)), None);
            let mut events = pointer(p, false);
            events.extend(noise);
            assert_eq!(h.frame(1, events), None);
        }
        for k in [Key::Space, Key::Enter] {
            let h = Offer::shown();
            h.buttons[i].request_focus();
            assert_eq!(h.frame(1, vec![]), None);
            let mut pressed = key(k);
            if k == Key::Space {
                pressed.push(Event::Text(" ".into()));
            }
            assert_eq!(h.frame(1, pressed), Some(wanted));
        }
    }
}
