//! Small, monochrome provider glyphs. The caller must verify the provider
//! instance; these do not identify an account or determine an action.
use egui::{
    Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2,
    pos2,
};

mod outlines;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum ProviderMark {
    Codex,
    Claude,
}

impl ProviderMark {
    pub(crate) fn for_driver(driver: &str) -> Option<Self> {
        match driver {
            "codex" => Some(Self::Codex),
            "claudeAgent" => Some(Self::Claude),
            _ => None,
        }
    }

    fn key(self, points: u8) -> Id {
        Id::new(("builtin-provider-icon", self, points))
    }

    // One handle per context, mark and logical size. Replace instead of
    // keeping a texture for every scale encountered while resizing.
    pub(crate) fn cached(self, ctx: &Context, points: u8) -> Option<TextureHandle> {
        ctx.data(|d| d.get_temp(self.key(points)))
    }

    fn texture(self, ctx: &Context, points: u8) -> TextureHandle {
        let px = (f32::from(points) * ctx.pixels_per_point())
            .round()
            .clamp(8., 96.) as usize;
        if let Some(handle) = self.cached(ctx, points)
            && handle.size() == [px, px]
        {
            return handle;
        }
        let outline = match self {
            Self::Codex => outlines::OPEN_AI,
            Self::Claude => outlines::CLAUDE,
        };
        let handle = ctx.load_texture(
            "provider-icon",
            rasterize(outline, px),
            TextureOptions::LINEAR,
        );
        ctx.data_mut(|d| d.insert_temp(self.key(points), handle.clone()));
        handle
    }

    pub(crate) fn paint(self, p: &Painter, center: Pos2, points: u8, foreground: Color32) {
        let rect = Rect::from_center_size(center, Vec2::splat(f32::from(points)));
        if !p.is_visible() || !rect.intersects(p.clip_rect()) {
            return;
        }
        let texture = self.texture(p.ctx(), points);
        let tint = match self {
            Self::Codex => foreground,
            Self::Claude => Color32::from_rgba_unmultiplied(0xd9, 0x77, 0x57, foreground.a()),
        };
        p.image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            tint,
        );
    }
}

// Even-odd scan conversion. Integrate horizontal coverage exactly at eight
// vertical samples per pixel, retaining the open spaces at 1x and 2x.
fn rasterize(contours: outlines::Outline, px: usize) -> ColorImage {
    const SAMPLES: usize = 8;
    let scale = px as f32 / 4096.;
    let mut coverage = vec![0_f32; px * px];
    let mut xs = Vec::new();
    for scan in 0..px * SAMPLES {
        let y = (scan as f32 + 0.5) / (SAMPLES as f32 * scale);
        xs.clear();
        for contour in contours {
            for edge in contour.windows(2) {
                let [x0, y0] = edge[0].map(f32::from);
                let [x1, y1] = edge[1].map(f32::from);
                if (y0 > y) != (y1 > y) {
                    xs.push((x0 + (y - y0) * (x1 - x0) / (y1 - y0)) * scale);
                }
            }
        }
        xs.sort_unstable_by(f32::total_cmp);
        debug_assert!(xs.len().is_multiple_of(2));
        for &[left, right] in xs.as_chunks::<2>().0 {
            for col in left as usize..(right.ceil() as usize).min(px) {
                let x = col as f32;
                coverage[(scan / SAMPLES) * px + col] += right.min(x + 1.) - left.max(x);
            }
        }
    }
    let pixels = coverage
        .into_iter()
        .map(|value| Color32::from_white_alpha((value * (255. / SAMPLES as f32)).round() as u8))
        .collect();
    ColorImage::new([px, px], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_have_partial_edges_and_distinct_solid_and_open_centres() {
        for px in [8, 14, 16, 18, 20, 28, 32, 40, 96] {
            for (shape, solid) in [(outlines::OPEN_AI, false), (outlines::CLAUDE, true)] {
                let image = rasterize(shape, px);
                assert_eq!(image.size, [px, px]);
                assert_eq!(image.pixels[0].a(), 0);
                assert_eq!(image.pixels[(px / 2) * (px + 1)].a() > 128, solid);
                assert!(image.pixels.iter().any(|v| (1..255).contains(&v.a())));
                let sum: usize = image.pixels.iter().map(|p| usize::from(p.a())).sum();
                let area = sum as f32 / (255 * px * px) as f32;
                assert!((0.2..0.6).contains(&area));
                assert!(shape.iter().all(|path| path.first() == path.last()));
            }
        }
    }

    #[test]
    fn texture_cache_is_local_to_the_context_and_replaces_an_old_scale() {
        let ctx = Context::default();
        let mark = ProviderMark::Codex;
        let mut sizes = Vec::new();
        for scale in [1., 1., 2., 2.] {
            let mut raw = egui::RawInput::default();
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let _ = ctx.run(raw, |ctx| {
                let icon = mark.texture(ctx, 16);
                sizes.push((icon.id(), icon.size()));
                assert_ne!(icon.id(), ProviderMark::Claude.texture(ctx, 16).id());
            });
        }
        assert_eq!(sizes.len(), 4);
        assert_eq!(sizes[0].1, [16, 16]);
        assert_eq!(sizes[0], sizes[1]);
        assert_ne!(sizes[1].0, sizes[2].0);
        assert_eq!(sizes[2].1, [32, 32]);
        assert_eq!(sizes[2], sizes[3]);
        assert!(mark.cached(&Context::default(), 16).is_none());
        assert!(mark.cached(&ctx, 20).is_none());
    }
}
