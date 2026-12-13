//! Two static Latin instances of the fork's @fontsource-variable/inter 5.3.0
//! (inter-latin-wght-normal.woff2, SHA256 3100e775e8616cd2611beecfa23a4263d7037586789b43f035236a2e6fbd4c62).
//! Pinned with fontTools at wght=400 and 500, without changing outlines.
//! Latin GPOS pair advances are mirrored in a legacy kern table for ab_glyph.
//! The full OFL is in heading/OFL.txt and name ID 13 of each embedded font.
//! The ordinary editor, code and terminal font families stay untouched.

use egui::{FontData, FontDefinitions, FontFamily, FontId, Painter};

const REGULAR: &str = "draft-heading-regular";
const MEDIUM: &str = "draft-heading-medium";

pub(crate) fn install(fonts: &mut FontDefinitions) {
    for (key, bytes) in [
        (REGULAR, include_bytes!("heading/inter-400.ttf").as_slice()),
        (MEDIUM, include_bytes!("heading/inter-500.ttf").as_slice()),
    ] {
        let mut fallback = fonts.families[&FontFamily::Proportional].clone();
        fallback.insert(0, key.into());
        // Align the baseline of the named Latin faces with the fork's line
        // boxes; do not shift fallback CJK or the default proportional font.
        let mut data = FontData::from_static(bytes);
        data.tweak.y_offset_factor = 1. / 30.;
        fonts.font_data.insert(key.into(), data.into());
        fonts
            .families
            .insert(FontFamily::Name(key.into()), fallback);
    }
}

pub(crate) fn font(p: &Painter, size: f32, medium: bool) -> FontId {
    let key = if medium { MEDIUM } else { REGULAR };
    let family = FontFamily::Name(key.into());
    // Font definitions are applied on the next frame. Fall back during the
    // first one, and on hosts that intentionally supply their own fonts.
    if p.fonts(|f| f.definitions().families.contains_key(&family)) {
        FontId::new(size, family)
    } else {
        FontId::proportional(size)
    }
}
