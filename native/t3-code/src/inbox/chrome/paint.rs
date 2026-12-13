//! Native, resolution-independent chrome. No downloads or external artwork.
use super::*;
use egui::{Align2, FontId, Mesh, Painter, Pos2, Rect, Shape, StrokeKind};

/// A soft blue wash behind the fork's own name and a faint drafting grid.
/// Interpolate over the live panel width; never stretch a screenshot.
pub(super) fn backdrop(ui: &Ui) {
    let start = ui.cursor().left_top() - vec2(f32::from(MARGIN.left), f32::from(MARGIN.top));
    let rect = Rect::from_min_size(
        start,
        vec2(
            ui.available_width() + f32::from(MARGIN.left) + f32::from(MARGIN.right) - 1.,
            70.,
        ),
    );
    let p = ui.painter().with_clip_rect(rect);
    let bands = [
        (0., [29, 87, 225]),
        (0.16, [24, 62, 209]),
        (0.38, [36, 101, 233]),
        (0.54, [55, 136, 249]),
        (0.74, [113, 190, 255]),
        (0.88, [99, 192, 255]),
        (1., [79, 163, 251]),
    ];
    let mut mesh = Mesh::default();
    let cols = bands.len() as u32;
    for (y, alpha) in [
        (0., 1.),
        (19., 1.),
        (30., 0.93),
        (41., 0.7),
        (50., 0.34),
        (58., 0.11),
        (70., 0.),
    ] {
        for (x, [r, g, b]) in bands {
            let rgb = Color32::from_rgb(r, g, b);
            mesh.colored_vertex(start + vec2(x * rect.width(), y), blend(rgb, side(), alpha));
            let n = mesh.vertices.len() as u32;
            if n > cols && x > 0. {
                mesh.add_triangle(n - cols - 2, n - cols - 1, n - 1);
                mesh.add_triangle(n - cols - 2, n - 1, n - 2);
            }
        }
    }
    p.add(Shape::mesh(mesh));
    for i in 0..=(rect.width() / 6.) as usize {
        let a = if i % 4 == 0 { 20 } else { 9 };
        let pt = start + vec2(i as f32 * 6., 0.);
        p.line_segment(
            [pt, pt + vec2(0., 48.)],
            Stroke::new(0.8_f32, Color32::from_white_alpha(a)),
        );
    }
    for i in 0..9 {
        let a = if i % 4 == 0 { 20 } else { 9 };
        let pt = start + vec2(0., i as f32 * 6.);
        p.line_segment(
            [pt, pt + vec2(rect.width(), 0.)],
            Stroke::new(0.8_f32, Color32::from_white_alpha(a)),
        );
    }
    for (x, y) in [(0.59, 41.), (0.76, 23.), (0.88, 37.), (0.95, 9.)] {
        let pt = start + vec2(rect.width() * x, y);
        for d in [vec2(3., 0.), vec2(0., 3.)] {
            p.line_segment(
                [pt - d, pt + d],
                Stroke::new(0.8_f32, Color32::from_white_alpha(95)),
            );
        }
    }
}

fn blend(front: Color32, back: Color32, strength: f32) -> Color32 {
    let channel = |a, b| (f32::from(a) * strength + f32::from(b) * (1. - strength)).round() as u8;
    Color32::from_rgb(
        channel(front.r(), back.r()),
        channel(front.g(), back.g()),
        channel(front.b(), back.b()),
    )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Glyph {
    Hide,
    Show,
    Compose,
    Folder,
    Search,
    Details,
    Bottom,
    Right,
    Usage,
    Gear,
    Pull,
    Chevron,
    Standard(Icon),
}

pub(super) fn glyph(ui: &Ui, at: Pos2, glyph: Glyph, color: Color32) {
    let p = ui.painter();
    let pen = Stroke::new(1.15_f32, color);
    let point = |x, y| at + vec2(x, y);
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            pen,
        ));
    };
    let square = || {
        p.rect_stroke(
            Rect::from_center_size(at, vec2(12., 12.)),
            2,
            pen,
            StrokeKind::Middle,
        );
    };
    match glyph {
        Glyph::Hide | Glyph::Show => {
            square();
            path(&[(-2., -6.), (-2., 6.)]);
            let sign = if glyph == Glyph::Hide { 1. } else { -1. };
            path(&[(2. + sign, -2.), (2. - sign, 0.), (2. + sign, 2.)]);
        }
        Glyph::Compose => {
            path(&[
                (0., -6.),
                (-5., -6.),
                (-6., -5.),
                (-6., 5.),
                (-5., 6.),
                (5., 6.),
                (6., 5.),
                (6., 0.),
            ]);
            path(&[
                (-2., 2.),
                (-1.6, -0.4),
                (4.6, -6.6),
                (6.6, -4.6),
                (0.4, 1.6),
                (-2., 2.),
            ]);
        }
        Glyph::Folder => path(&[
            (-6.5, -5.),
            (-5.5, -6.),
            (-2., -6.),
            (0., -4.),
            (5.5, -4.),
            (6.5, -3.),
            (6.5, 4.),
            (5.5, 5.),
            (-5.5, 5.),
            (-6.5, 4.),
            (-6.5, -5.),
        ]),
        Glyph::Search => {
            p.circle_stroke(point(-1., -1.), 5.25, pen);
            path(&[(2.75, 2.75), (6., 6.)]);
        }
        Glyph::Details => {
            square();
            for y in [-3., 0., 3.] {
                path(&[(-3.25, y), (3.25, y)]);
            }
        }
        Glyph::Bottom => {
            square();
            path(&[(-6., 1.8), (6., 1.8)]);
        }
        Glyph::Right => {
            square();
            path(&[(1.8, -6.), (1.8, 6.)]);
        }
        Glyph::Gear => {
            let tooth = (0..32)
                .map(|i| {
                    let angle = std::f32::consts::TAU * (i as f32 + 0.5) / 32.;
                    let r = if matches!(i % 4, 1 | 2) { 6.55 } else { 5. };
                    at + vec2(angle.cos(), angle.sin()) * r
                })
                .collect();
            p.add(Shape::closed_line(tooth, pen));
            p.circle_stroke(at, 2.1, pen);
        }
        Glyph::Pull => {
            for (x, y) in [(-4.5, -4.5), (-4.5, 4.5), (4.5, 4.5)] {
                p.circle_stroke(point(x, y), 1.6, pen);
            }
            path(&[(-4.5, -3.), (-4.5, 3.)]);
            path(&[(0., -4.5), (3., -4.5), (4.5, -3.), (4.5, 3.)]);
            path(&[(2., -6.5), (0., -4.5), (2., -2.5)]);
        }
        Glyph::Usage => {
            for (x, y) in [(-4., -1.), (0., -6.), (4., 2.)] {
                path(&[(x, y), (x, 6.)]);
            }
        }
        Glyph::Chevron => path(&[(-2., -3.), (1., 0.), (-2., 3.)]),
        Glyph::Standard(icon_id) => icon(ui, at, icon_id, color),
    }
}

/// Use the title only, never a path, project id, or favicon URL.
pub(crate) fn project_name(project: &Value) -> &str {
    let name = s(project, "title").trim();
    if project["isScratch"] == true {
        tr("No project", "프로젝트 없음")
    } else if name.is_empty() || name == s(project, "id") || name.contains(['/', '\\', '\n', '\r'])
    {
        tr("Project", "프로젝트")
    } else {
        name
    }
}

fn initials(name: &str) -> String {
    let mut words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty());
    let Some(first) = words.next() else {
        return "PR".into();
    };
    let mut letters = first.chars();
    let a = letters.next().unwrap_or('P');
    if matches!(a, '\u{1100}'..='\u{11ff}'|'\u{3040}'..='\u{30ff}'|'\u{3130}'..='\u{318f}'|'\u{3400}'..='\u{9fff}'|'\u{ac00}'..='\u{d7af}'|'\u{20000}'..='\u{323af}')
    {
        return a.to_string();
    }
    let b = letters
        .find(|c| c.is_numeric())
        .or_else(|| words.next_back()?.chars().next())
        .or_else(|| first.chars().next_back())
        .unwrap_or(a);
    [a, b]
        .into_iter()
        .map(|c| c.to_uppercase().next().unwrap_or(c))
        .collect()
}

// Same color ordering and case-insensitive 31-based seed as projectIdentity.ts.
fn tone(name: &str) -> Color32 {
    const SWATCHES: [[u8; 3]; 18] = [
        [75, 85, 99],
        [231, 0, 11],
        [245, 73, 0],
        [225, 113, 0],
        [208, 135, 0],
        [94, 165, 0],
        [0, 166, 62],
        [0, 153, 102],
        [0, 150, 137],
        [0, 146, 184],
        [0, 132, 209],
        [21, 93, 252],
        [79, 57, 246],
        [127, 34, 254],
        [152, 16, 250],
        [200, 0, 222],
        [230, 0, 118],
        [236, 0, 63],
    ];
    let i = name
        .trim()
        .chars()
        .flat_map(char::to_lowercase)
        .fold(0_usize, |h, c| (h * 31 + c as usize) % SWATCHES.len());
    let [r, g, b] = SWATCHES[i];
    Color32::from_rgb(r, g, b)
}

pub(crate) fn monogram(p: &Painter, at: Pos2, name: &str, size: f32) {
    let rect = Rect::from_center_size(at, vec2(size, size));
    let p = p.with_clip_rect(rect);
    let mut fg = tone(name);
    if canvas().r() < 128 {
        fg = blend(fg, Color32::WHITE, 0.56);
    }
    p.rect_filled(rect, 4, fg.gamma_multiply(0.14));
    p.text(
        at,
        Align2::CENTER_CENTER,
        initials(name),
        FontId::monospace(size * 0.57),
        fg,
    );
}

pub(crate) fn machine(p: &Painter, at: Pos2, portable: bool) {
    let stroke = Stroke::new(1_f32, muted());
    if portable {
        p.rect_stroke(
            Rect::from_center_size(at - vec2(0., 1.), vec2(10., 7.)),
            1,
            stroke,
            StrokeKind::Middle,
        );
        p.line_segment([at - vec2(6., -4.), at + vec2(6., 4.)], stroke);
    } else {
        for dy in [-3., 3.] {
            let c = at + vec2(0., dy);
            p.rect_stroke(
                Rect::from_center_size(c, vec2(12., 4.)),
                1,
                stroke,
                StrokeKind::Middle,
            );
            p.rect_filled(
                Rect::from_center_size(c - vec2(3., 0.), vec2(1., 1.)),
                0,
                muted(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monogram_uses_label_not_path_or_server_keys() {
        crate::locale::activate(crate::locale::Language::Korean);
        for (name, expected) in [
            ("Sample Project", "SP"),
            ("T3 Code", "T3"),
            ("한글 이름", "한"),
            ("desk-api-v2", "DV"),
            ("///", "PR"),
            ("Kai", "KI"),
        ] {
            assert_eq!(initials(name), expected);
        }
        assert_eq!(tone("Sample Project"), Color32::from_rgb(236, 0, 63));
        for hidden in [
            "private",
            "/private/path",
            "C:\\private\\root",
            "one\nprivate",
            "",
        ] {
            assert_eq!(
                project_name(&json!({"title":hidden,"id":"private"})),
                "프로젝트"
            );
        }
    }
}
