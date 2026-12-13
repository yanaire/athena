use super::*;

fn painted(text: &str, width: f32, occupied: f32, enabled: bool, clip: f32) -> Option<Rect> {
    let ctx = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    crate::theme::heading::install(&mut fonts);
    ctx.set_fonts(fonts);
    let out = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            if !enabled {
                ui.disable();
            }
            let pick = Rect::from_min_size(pos2(20., 20.), vec2(width, 32.));
            let mut bounds = pick;
            bounds.max.x -= clip;
            ui.set_clip_rect(bounds);
            let next = ui.next_auto_id();
            let previous = ui.available_rect_before_wrap();
            jump_hint(ui, pick, pick.left() + occupied, text);
            assert_eq!(next, ui.next_auto_id());
            assert_eq!(previous, ui.available_rect_before_wrap());
        });
    });
    out.shapes.into_iter().find_map(|s| {
        let egui::Shape::Text(t) = s.shape else {
            return None;
        };
        assert_eq!(t.galley.text(), text);
        assert!(!t.galley.elided);
        Some(Rect::from_min_size(t.pos, t.galley.size()))
    })
}

#[test]
fn keycap_has_no_interaction_or_layout_and_never_uses_clipped_space() {
    for text in ["Ctrl+1", "Alt+Shift+9"] {
        let r = painted(text, 255., 123., true, 0.).unwrap();
        assert!(r.left() > 149. && r.right() < 270. && (r.center().y - 36.).abs() < 1.);
        assert!(painted(text, 255., 234., true, 0.).is_none());
        assert!(painted(text, 255., 123., false, 0.).is_none());
        assert!(painted(text, 255., 123., true, 10.).is_none());
        assert!(painted(text, 190., 45., true, 0.).is_none());
    }
    for text in [
        "",
        "Ctrl+\n9",
        " Ctrl+2",
        "123456789012345678901234567890123",
    ] {
        assert!(painted(text, 255., 45., true, 0.).is_none());
    }
}
