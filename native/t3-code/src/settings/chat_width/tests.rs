use super::super::{SendShortcut, Settings};
use super::ChatWidth::{self, Comfortable, Full, Wide};
use egui::{
    Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, pos2, vec2,
};
use serde_json::json;

#[test]
fn stored_width_roundtrips_without_resetting_legacy_settings_and_drafts() {
    for (raw, mode, key) in [
        (json!("comfortable"), Comfortable, "comfortable"),
        (json!("wide"), Wide, "wide"),
        (json!("full"), Full, "full"),
        (json!("future"), Comfortable, "comfortable"),
        (json!({"value":"wide"}), Comfortable, "comfortable"),
        (json!(null), Comfortable, "comfortable"),
    ] {
        let p = Settings::new(&json!({"preferences": {
            "chatWidth": raw, "send_enter":false, "theme":"dark", "auto_title":true,
            "stash":["이어서 쓸 문장",{"text":"memo", "attachments":[{"id":"a"}]}],
        }}))
        .prefs;
        assert_eq!(p.chat_width, mode);
        assert_eq!(p.theme, "dark");
        assert!(p.auto_title && p.send_shortcut == SendShortcut::Modified);
        let saved = json!({"preferences":p});
        assert_eq!(saved["preferences"]["chatWidth"], key);
        let restored = Settings::new(&saved).prefs;
        assert_eq!(restored.chat_width, mode);
        assert_eq!(restored.stash.len(), 2);
        assert_eq!(restored.stash[0].text, "이어서 쓸 문장");
        assert_eq!(restored.stash[1].attachments[0]["id"], "a");
    }
    assert_eq!(
        Settings::new(&json!({"preferences":{"compact":true}}))
            .prefs
            .chat_width,
        Comfortable
    );
}

#[test]
fn lane_centers_messages_and_composer_in_the_remaining_panel() {
    for (viewport, available, expected) in [
        (639., 550., [526.; 3]),
        (640., 550., [454.; 3]),
        (1024., 768., [672.; 3]),
        (1280., 1024., [736., 928., 928.]),
        (1600., 1344., [736., 1152., 1248.]),
        (1600., 350., [326.; 3]), // collapsed by a second native side panel
        (1600., 0., [0.; 3]),
        (1600., 10., [0.; 3]),
    ] {
        let outer = Rect::from_min_size(pos2(256., 51.), vec2(available, 650.));
        for (mode, width) in [Comfortable, Wide, Full].into_iter().zip(expected) {
            let lane = mode.lane(outer, viewport);
            assert_eq!(lane.width(), width);
            assert_eq!(lane.center(), outer.center());
            assert_eq!(lane.height(), outer.height());
            assert!(outer.contains_rect(lane));
        }
    }
}

fn controls(ctx: &Context, mode: &mut ChatWidth, label: &str, events: Vec<Event>) -> Pos2 {
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 300.))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| mode.controls(ui));
        },
    );
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label => {
                Some(t.galley.rect.translate(t.pos.to_vec2()).center())
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn appearance_choices_accept_pointer_and_keyboard() {
    crate::locale::activate(crate::locale::Language::Korean);
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    let mut mode = Comfortable;
    for (label, expected) in [("넓게", Wide), ("전체 폭", Full), ("기본", Comfortable)] {
        let pos = controls(&ctx, &mut mode, label, vec![]);
        for pressed in [true, false] {
            controls(
                &ctx,
                &mut mode,
                label,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(mode, expected);
    }
    let ctx = Context::default();
    crate::theme::apply(&ctx, true, [61, 91, 203]);
    mode = Full;
    controls(&ctx, &mut mode, "기본", vec![]);
    for key in [Key::Tab, Key::Enter] {
        controls(
            &ctx,
            &mut mode,
            "기본",
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert_eq!(mode, Comfortable);
}
