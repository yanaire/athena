//! Pointer changes only; these synthetic labels have no external opener.
use super::super::Block;
use egui::{
    CentralPanel, Context, Event, Id, Modifiers, OutputCommand, PointerButton, Pos2, RawInput, vec2,
};

const FILE: &str = "a";
const WEB: &str = "https://example.invalid/a";

fn step(
    ctx: &Context,
    url: &str,
    visit: u64,
    events: &[bool],
    button: PointerButton,
) -> (bool, bool) {
    let mut file = false;
    let pos = Pos2::ZERO + vec2(15., 17.);
    let mut raw = vec![Event::PointerMoved(pos)];
    raw.extend(events.iter().map(|&pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }));
    let out = ctx.run(
        RawInput {
            events: raw,
            ..Default::default()
        },
        |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let mut block = Block {
                    file_reply: Some((Id::new(visit), "body")),
                    links: vec![url.to_owned()],
                    ..Default::default()
                };
                block.show_links(ui);
                file = block.selected.is_some();
            });
        },
    );
    let mut web = false;
    for cmd in out.platform_output.commands {
        let OutputCommand::OpenUrl(open) = cmd else {
            panic!("unexpected output")
        };
        assert!(!web && open.url == url);
        web = true;
    }
    (file, web)
}

#[test]
fn a_pointer_capture_cannot_cross_targets_visits_or_return_trips() {
    use PointerButton::{Middle, Primary};
    for (target, button) in [(FILE, Primary), (WEB, Primary), (WEB, Middle)] {
        let other = if target == WEB { FILE } else { WEB };
        for (url, visit) in [(target, 2), (other, 1)] {
            for back in [true, false] {
                let ctx = Context::default();
                let frame = |url, visit, events: &[bool]| step(&ctx, url, visit, events, button);
                frame(target, 1, &[]);
                assert_eq!(frame(target, 1, &[true]), (false, false));
                let (end, owner) = if back {
                    assert_eq!(frame(url, visit, &[]), (false, false));
                    (target, 1)
                } else {
                    (url, visit)
                };
                assert_eq!(frame(end, owner, &[false]), (false, false));
                frame(target, 1, &[]);
                assert_eq!(frame(target, 1, &[true]), (false, false));
                assert_eq!(frame(target, 1, &[false]), (target == FILE, target == WEB));
            }
        }
    }
}

#[test]
fn a_release_followed_by_a_new_press_is_not_a_fresh_click() {
    for target in [FILE, WEB] {
        let ctx = Context::default();
        let frame =
            |visit, events: &[bool]| step(&ctx, target, visit, events, PointerButton::Primary);
        frame(1, &[]);
        assert_eq!(frame(1, &[true]), (false, false));
        assert_eq!(frame(2, &[false, true]), (false, false));
        assert_eq!(frame(2, &[false]), (false, false));
        assert_eq!(frame(2, &[true, false]), (target == FILE, target == WEB));
    }
}
