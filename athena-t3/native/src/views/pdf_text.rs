//! Best-effort reading text in drawing order. Do not run OCR, interpret links
//! or send invisible glyphs to a chat. Users see the text before they select it.
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, SoftMask, TransformExt,
    font::{Glyph, GlyphRun},
    hayro_cmap::BfString,
    hayro_syntax::page::Page,
    interpret_page,
    kurbo::{BezPath, Rect},
};

const PAGE_LIMIT: usize = 512 * 1024;

#[derive(Default)]
struct Words {
    out: String,
    previous: Option<(f64, f64)>,
}

impl Device<'_> for Words {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) {
            return;
        }
        for glyph in run.glyphs() {
            if self.out.len() >= PAGE_LIMIT {
                return;
            }
            let Some(chars) = glyph.as_unicode() else {
                continue;
            };
            let [a, b, c, d, x, y] = (props.transform * glyph.transform()).as_coeffs();
            let height = (1000. * c.hypot(d)).max(1.);
            let advance = match &**glyph {
                Glyph::Outline(g) => g.advance_width(),
                Glyph::Type3(g) => g.advance_width(),
            }
            .unwrap_or(500.);
            if let Some((end, base)) = self.previous {
                if (base - y).abs() > height * 0.55 || x + height * 1.5 < end {
                    if !self.out.ends_with('\n') {
                        self.out.push('\n');
                    }
                } else if x - end > height * 0.18 && !self.out.ends_with(char::is_whitespace) {
                    self.out.push(' ');
                }
            }
            self.previous = Some((x + a.hypot(b) * f64::from(advance), y));
            match chars {
                BfString::Char(ch) if !ch.is_control() => self.out.push(ch),
                BfString::String(s) => self
                    .out
                    .extend(s.chars().filter(|c| !c.is_control()).take(256)),
                _ => {}
            }
        }
    }
}

pub(super) fn extract(page: &Page<'_>) -> String {
    with_cache(page, &InterpreterCache::new())
}
pub(super) fn with_cache<'a>(page: &Page<'a>, cache: &InterpreterCache<'a>) -> String {
    let (w, h) = page.render_dimensions();
    let mut ctx = Context::new(
        page.initial_transform(true).to_kurbo(),
        Rect::new(0., 0., f64::from(w), f64::from(h)),
        cache,
        page.xref(),
        Default::default(),
    );
    let mut words = Words::default();
    interpret_page(page, &mut ctx, &mut words);
    words.out
}

#[test]
fn extracts_real_measurement_paragraph() {
    let data =
        include_bytes!("../../../../docs/native-engine/evidence/synthetic-emg/manuscript.pdf");
    let doc = hayro::hayro_syntax::Pdf::new(data.to_vec()).unwrap();
    let text = extract(&doc.pages()[1]);
    assert!(
        text.contains("Measured evidence appendix") && text.contains("Question and inputs"),
        "{:.300}",
        text
    );
}
