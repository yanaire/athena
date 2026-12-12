//! A locally drawn code mark. No upstream icon files are required.
use eframe::egui::IconData;

pub fn icon(size: u32) -> IconData {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    let coverage = |x: f32, y: f32| {
        let radius = 0.235;
        let dx = (x.abs() - 0.5 + radius).max(0.);
        let dy = (y.abs() - 0.5 + radius).max(0.);
        let alpha = ((radius - dx.hypot(dy)) * size as f32 + 0.5).clamp(0., 1.);
        // Two rounded chevrons and a shorter diagonal stroke.
        let distance = |a: f32, b: f32, c: f32, d: f32| {
            let (u, v) = (c - a, d - b);
            let t = (((x - a) * u + (y - b) * v) / (u * u + v * v)).clamp(0., 1.);
            (x - a - t * u).hypot(y - b - t * v)
        };
        let mut gap = distance(0.06, -0.22, -0.06, 0.22);
        for sign in [1., -1.] {
            for side in [1., -1.] {
                gap = gap.min(distance(sign * 0.19, side * 0.14, sign * 0.33, 0.));
            }
        }
        let ink = ((0.039 - gap) * size as f32 + 0.5).clamp(0., 1.);
        let blend = |color: f32| ((color * (1. - ink) + 255. * ink).clamp(0., 255.)) as u8;
        [
            blend(63. - 35. * y),
            blend(86. - 69. * y),
            blend(207. - 34. * y),
            (alpha * 255.) as u8,
        ]
    };
    for row in 0..size {
        for col in 0..size {
            let centered = |n| (n as f32 + 0.5) / (size as f32) - 0.5;
            pixels.extend_from_slice(&coverage(centered(col), centered(row)));
        }
    }
    IconData {
        rgba: pixels,
        width: size,
        height: size,
    }
}
