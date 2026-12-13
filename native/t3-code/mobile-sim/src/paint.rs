//! Small CPU painter for a synthetic egui frame. No textures supplied by
//! clients, callback primitives, device graphics contexts, or platform code.
use super::Frame;
use egui::{ColorImage, Context, FullOutput, ImageData, Pos2, Rect, TextureId, pos2};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Canvas {
    textures: HashMap<TextureId, ColorImage>,
    pub(super) pixels: Vec<u8>,
}

impl Canvas {
    // Apply all updates, even if another event or layout pass superseded the
    // frame. A subsequent delta can depend on exactly these newly added glyphs.
    fn update(&mut self, out: &FullOutput) -> Option<()> {
        for (id, delta) in &out.textures_delta.set {
            let ImageData::Color(patch) = &delta.image;
            let [w, h] = patch.size;
            if w == 0 || h == 0 || w.checked_mul(h)? != patch.pixels.len() {
                return None;
            }
            if let Some([x, y]) = delta.pos {
                let full = self.textures.get_mut(id)?;
                if x.checked_add(w)? > full.width() || y.checked_add(h)? > full.height() {
                    return None;
                }
                for (i, row) in patch.pixels.chunks_exact(w).enumerate() {
                    let offset = (i + y) * full.width() + x;
                    full.pixels
                        .get_mut(offset..offset + w)?
                        .copy_from_slice(row);
                }
            } else {
                self.textures.insert(*id, (**patch).clone());
            }
        }
        Some(())
    }

    pub(super) fn skip(&mut self, out: FullOutput) -> Option<()> {
        self.update(&out)?;
        for id in out.textures_delta.free {
            self.textures.remove(&id);
        }
        Some(())
    }

    pub(super) fn draw(
        &mut self,
        ctx: &Context,
        out: FullOutput,
        [w, h]: [usize; 2],
        scene: u32,
    ) -> Option<Frame> {
        self.update(&out)?;
        let scale = out.pixels_per_point;
        let length = w.checked_mul(h)?.checked_mul(4)?;
        // The safe-area inset outside the egui panel must never show a prior frame.
        self.pixels.clear();
        self.pixels.resize(length, 255);
        let pixels = &mut self.pixels;
        let mut rendered = false;
        for prim in ctx.tessellate(out.shapes, scale) {
            let egui::epaint::Primitive::Mesh(m) = prim.primitive else {
                return None;
            };
            let img = self.textures.get(&m.texture_id)?;
            let (triangles, leftover) = m.indices.as_chunks::<3>();
            if !leftover.is_empty() {
                return None;
            }
            for tri in triangles {
                let mut v = [
                    *m.vertices.get(tri[0] as usize)?,
                    *m.vertices.get(tri[1] as usize)?,
                    *m.vertices.get(tri[2] as usize)?,
                ];
                let det = cross(v[0].pos, v[1].pos, v[2].pos);
                if det.abs() < 1e-7 {
                    continue;
                }
                if det < 0. {
                    v.swap(1, 2);
                }
                let [a, b, c] = v.map(|p| p.pos);
                let r = Rect::from_points(&[a, b, c]).intersect(prim.clip_rect);
                let inside = [inclusive(b, c), inclusive(c, a), inclusive(a, b)];
                let colors = v.map(|p| p.color.to_array().map(f32::from));
                for y in
                    ((r.min.y * scale).floor() as usize)..((r.max.y * scale).ceil() as usize).min(h)
                {
                    for x in ((r.min.x * scale).floor() as usize)
                        ..((r.max.x * scale).ceil() as usize).min(w)
                    {
                        let at = pos2((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
                        if !prim.clip_rect.contains(at) {
                            continue;
                        }
                        let d = [cross(b, c, at), cross(c, a, at), cross(a, b, at)];
                        if d.iter()
                            .zip(inside)
                            .any(|(&z, inc)| z < 0. || (z == 0. && !inc))
                        {
                            continue;
                        }
                        let [i, j, k] = d.map(|z| z / det.abs());
                        let uv =
                            v[0].uv.to_vec2() * i + v[1].uv.to_vec2() * j + v[2].uv.to_vec2() * k;
                        let mut tex = sample(img, uv.to_pos2());
                        for q in 0..4 {
                            tex[q] *=
                                (colors[0][q] * i + colors[1][q] * j + colors[2][q] * k) / 255.;
                        }
                        let p = (y * w + x) * 4;
                        for q in 0..4 {
                            pixels[p + q] = (tex[q]
                                + (1. - tex[3] / 255.) * f32::from(pixels[p + q]))
                            .round()
                            .clamp(0., 255.) as u8;
                        }
                    }
                }
                rendered = true;
            }
        }

        for id in out.textures_delta.free {
            self.textures.remove(&id);
        }
        rendered.then_some(Frame {
            rgba: pixels.as_ptr(),
            length,
            width: w.try_into().ok()?,
            height: h.try_into().ok()?,
            scene,
        })
    }
}

fn sample(img: &ColorImage, uv: Pos2) -> [f32; 4] {
    let p = (uv.x * img.width() as f32 - 0.5).clamp(0., (img.width() - 1) as f32);
    let q = (uv.y * img.height() as f32 - 0.5).clamp(0., (img.height() - 1) as f32);
    let (u, v) = (p.fract(), q.fract());
    let mut px = [0.; 4];
    for (i, wx) in [(p.floor(), 1. - u), (p.ceil(), u)] {
        for (j, wy) in [(q.floor(), 1. - v), (q.ceil(), v)] {
            let texel = img.pixels[j as usize * img.width() + i as usize].to_array();
            for (dst, c) in px.iter_mut().zip(texel) {
                *dst += wx * wy * f32::from(c);
            }
        }
    }
    px
}

fn cross(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}
fn inclusive(a: Pos2, b: Pos2) -> bool {
    b.y < a.y || (a.y == b.y && b.x > a.x)
}
