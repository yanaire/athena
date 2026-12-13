use super::*;
use egui::{Context, Event, Key, Modifiers, PointerButton, RawInput};
use std::collections::HashSet;

#[test]
fn fork_slots_leave_a_stable_editor_and_prioritize_live_diff_and_permissions() {
    let original = slots(
        Rect::from_min_size(egui::pos2(312., 394.), vec2(656., 24.)),
        134.,
        89.,
        98.,
        false,
    );
    assert_eq!(original.checkout.left(), 312.);
    assert_eq!(original.checkout.width(), 134.);
    assert_eq!(original.branch.left(), 777.);
    assert_eq!(original.mode.left(), 870.);
    assert_eq!(original.mode.right(), 968.);
    for width in [340., 380., 424., 656., 1024.] {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(width, 24.));
        for checkout in [94., 134., 184.] {
            for branch in [89., 133., 900.] {
                for mode in [64., 98., 149., 173.] {
                    for dirty in [false, true] {
                        let s = slots(area, checkout, branch, mode, dirty);
                        for rect in [s.checkout, s.branch, s.mode] {
                            assert!(area.contains_rect(rect) && rect.width() >= 28.);
                        }
                        assert!(s.checkout.right() + 4. <= s.changes.left());
                        assert!(s.changes.right() <= s.branch.left());
                        assert!(s.branch.right() + 4. <= s.mode.left());
                        assert_eq!(s.mode.width(), mode);
                        assert!(s.changes.width() >= 0.);
                        if dirty {
                            assert!(s.changes.width() >= 100.);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn unknown_permissions_never_borrow_a_valid_mode_icon() {
    let known = [
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access",
    ]
    .map(permission);
    assert!(known[0] == Mark::Lock);
    assert_eq!(HashSet::from(known).len(), 4);
    for mode in ["", "supervised", "future", "all"] {
        assert!(permission(mode) == Mark::Unknown && !known.contains(&permission(mode)));
    }
}

#[test]
fn buttons_keep_identity_and_keyboard_activation_without_consuming_stale_clicks() {
    let ctx = Context::default();
    let center = egui::pos2(80., 32.);
    let ptr = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let key = |pressed| Event::Key {
        key: Key::Enter,
        pressed,
        repeat: false,
        physical_key: None,
        modifiers: Modifiers::NONE,
    };
    let frame = |label: &str, enabled: bool, events: Vec<Event>| {
        let mut result = None;
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if !enabled {
                        ui.disable();
                    }
                    let rect = Rect::from_center_size(center, vec2(92., 24.));
                    let r = button(ui, rect, Mark::Branch, label, label);
                    result = Some((r.id, r.clicked()));
                });
            },
        );
        result.unwrap()
    };
    let (id, _) = frame("ref", true, vec![]);
    assert!(!frame("ref", true, vec![Event::PointerMoved(center), ptr(true)]).1);
    let switched = frame("new", true, vec![ptr(false)]);
    assert_ne!(id, switched.0);
    assert!(!switched.1);
    frame("new", true, vec![ptr(true)]);
    assert!(frame("new", true, vec![ptr(false)]).1);
    frame("new", true, vec![ptr(true)]);
    assert!(!frame("new", false, vec![ptr(false)]).1);
    frame("new", true, vec![]);
    ctx.memory_mut(|m| m.request_focus(switched.0));
    assert!(frame("new", true, vec![key(true)]).1);
    assert!(!frame("new", true, vec![key(false)]).1);
}

#[test]
fn short_korean_permission_remains_text_even_below_the_compact_breakpoint() {
    let ctx = Context::default();
    let mut fonts = egui::FontDefinitions::default();
    crate::theme::heading::install(&mut fonts);
    ctx.set_fonts(fonts);
    let out = ctx.run(RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let label = "감독";
            let width = desired(ui, label);
            let rect = Rect::from_min_size(egui::pos2(20., 30.), vec2(width, 24.));
            button(ui, rect, Mark::Lock, label, label);
        });
    });
    assert!(
        out.shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()=="감독"))
    );
}
