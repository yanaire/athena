use super::*;

#[test]
fn regular_popup_face_needs_default_typography_and_room() {
    let ctx = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    crate::theme::heading::install(&mut fonts);
    ctx.set_fonts(fonts);
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.style_mut()
                .text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(14.));
            let face = crate::theme::heading::font(ui.painter(), 14., false);
            assert!(matches!(face.family, egui::FontFamily::Name(_)));
            assert_eq!(popup_font(ui, "GPT-6 Astra", 14., 180.), Some(face.clone()));
            assert_eq!(popup_font(ui, "GPT-6 Astra", 14., 20.), None);
            assert_eq!(popup_font(ui, "모델 검색...", 14., 180.), Some(face));
            ui.style_mut().override_font_id = Some(FontId::monospace(17.));
            assert_eq!(popup_font(ui, "Effort", 14., 180.), None);
            ui.style_mut().override_font_id = None;
            ui.style_mut().override_text_style = Some(egui::TextStyle::Button);
            assert_eq!(popup_font(ui, "Supervised", 12., 180.), None);
            ui.style_mut().override_text_style = None;
            ui.style_mut()
                .text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(19.));
            assert_eq!(popup_font(ui, "Effort", 14., 180.), None);
            ui.style_mut()
                .text_styles
                .insert(egui::TextStyle::Body, FontId::monospace(14.));
            assert_eq!(popup_font(ui, "Effort", 14., 180.), None);
        });
    });
}

#[test]
fn stale_proportional_fallbacks_keep_the_existing_family() {
    let ctx = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    crate::theme::heading::install(&mut fonts);
    // A host can replace the proportional chain after registration.
    fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .reverse();
    ctx.set_fonts(fonts);
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.style_mut()
                .text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(14.));
            assert_eq!(popup_font(ui, "한글/English", 14., 180.), None);
        });
    });
}
