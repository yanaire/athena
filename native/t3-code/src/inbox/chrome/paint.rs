//! Native, resolution-independent chrome. No downloads or external artwork.
use super::*;
use egui::{Align2, FontId, Mesh, Painter, Pos2, Rect, Shape, StrokeKind};

/// SidebarStageBackdrop uses a 96-unit drawing scaled to an 80 pt strip.
/// Keep its ruler and reflected blue wash anchored to the left when resized.
const SCALE: f32 = 80. / 96.;

fn paper(x: f32, y: f32, dark: bool) -> Color32 {
    let (low, mid, high) = if dark {
        ((16, 31, 110), (32, 80, 174), (58, 122, 209))
    } else {
        ((21, 56, 208), (52, 127, 248), (103, 194, 255))
    };
    let rgb = |(r, g, b)| Color32::from_rgb(r, g, b);
    // Project onto the (60,0) -> (220,96) axis and reflect at both ends.
    let t = ((x - 60. + 0.6 * y) / 217.6).rem_euclid(2.);
    let t = 1. - (t - 1.).abs();
    let base = if t < 0.5 {
        blend(rgb(mid), rgb(low), t * 2.)
    } else {
        blend(rgb(high), rgb(mid), t * 2. - 1.)
    };
    // Elliptical highlights repeat independently of the background wash.
    let x = x.rem_euclid(768.);
    let (center, axis, radius, core, glow, strength) = if x < 320. {
        (
            vec2(216., 14.),
            vec2(-0.731, 0.682),
            vec2(120., 84.),
            (212, 246, 255),
            (101, 200, 255),
            0.4,
        )
    } else if x < 592. {
        (
            vec2(474., 44.),
            vec2(-0.970, 0.242),
            vec2(156., 92.),
            (210, 255, 255),
            (72, 220, 245),
            0.34,
        )
    } else {
        (
            vec2(704., 18.),
            vec2(-0.819, 0.574),
            vec2(132., 88.),
            (217, 216, 255),
            (124, 139, 255),
            0.30,
        )
    };
    let d = vec2(x, y) - center;
    let r = (d.dot(axis) / radius.x).hypot(d.dot(axis.rot90()) / radius.y);
    if r >= 1. {
        return base;
    }
    let k = (r * 2.).min(1.);
    let halo = blend(rgb(glow), rgb(core), k);
    blend(halo, base, strength * (1. - k) + 0.16 * k.min(2. - r * 2.))
}

pub(super) fn backdrop(ui: &Ui) {
    let start = ui.cursor().left_top() - vec2(f32::from(MARGIN.left), f32::from(MARGIN.top));
    let width = ui.available_width() + f32::from(MARGIN.left) + f32::from(MARGIN.right) - 1.;
    let p = ui
        .painter()
        .with_clip_rect(Rect::from_min_size(start, vec2(width, 80.)));
    let dark = canvas().r() < 128;
    let mut mesh = Mesh::default();
    let cols = (width / 8.).ceil() as u32 + 1;
    // Combined gradient and mask at the CSS fade stops. The last row
    // exactly matches the live sidebar surface, including in dark mode.
    for (y, opacity) in [
        (0., 1.),
        (12., 1.),
        (22.4, 1.),
        (32., 0.9),
        (41.6, 0.7),
        (44., 0.63),
        (51.2, 0.42),
        (56., 0.289),
        (60., 0.18),
        (68., 0.04),
        (73.6, 0.),
    ] {
        let mask = ((73.6_f32 - y) / (73.6 - 44.)).clamp(0., 1.);
        let alpha = opacity * mask;
        for i in 0..cols {
            let x = (i as f32 * 8.).min(width);
            let rgb = paper(x / SCALE, y / SCALE, dark);
            mesh.colored_vertex(start + vec2(x, y), blend(rgb, side(), alpha));
            let n = mesh.vertices.len() as u32;
            if n > cols && i > 0 {
                mesh.add_triangle(n - cols - 2, n - cols - 1, n - 1);
                mesh.add_triangle(n - cols - 2, n - 1, n - 2);
            }
        }
    }
    p.add(Shape::mesh(mesh));
    let point = |x, y| start + vec2(x, y) * SCALE;
    let rule = |a, b, alpha| {
        p.line_segment(
            [a, b],
            Stroke::new(0.7_f32, Color32::from_white_alpha(alpha)),
        );
    };
    let grid = |i| if i % 4 == 0 { 24 } else { 10 };
    for i in 0..=(width / (SCALE * 8.)) as usize {
        let x = i as f32 * 8.;
        rule(point(x, 0.), point(x, 51.), grid(i));
        rule(
            point(x + 4., 0.),
            point(x + 4., if i % 4 == 2 { 4. } else { 2.5 }),
            72,
        );
    }
    for i in 0..8 {
        let pt = point(0., i as f32 * 8.);
        rule(pt, pt + vec2(width, 0.), grid(i));
    }
    for (x, y, alpha) in [(146., 51., 83), (231., 26., 83), (196., 38., 28)] {
        for d in [vec2(2.5, 0.), vec2(0., 2.5)] {
            rule(point(x, y) - d, point(x, y) + d, alpha);
        }
    }
    for i in 0..11 {
        let radial = |j: f32| {
            point(196., 38.) + egui::Vec2::angled(j * std::f32::consts::TAU / 11.) * (13. * SCALE)
        };
        rule(radial(i as f32), radial(i as f32 + 0.45), 51);
    }
    for (x, y, dx, dy, alpha) in [
        (180., 64., 84., 0., 38),
        (276., 10., 0., 34., 68),
        (348., 30., 80., 0., 68),
    ] {
        let a = point(x, y);
        let b = point(x + dx, y + dy);
        let tick = if dx == 0. {
            vec2(2.5, 0.)
        } else {
            vec2(0., 2.5)
        };
        p.extend(Shape::dashed_line(
            &[a, b],
            Stroke::new(0.7_f32, Color32::from_white_alpha(alpha)),
            3.5,
            3.5,
        ));
        for pt in [a, b] {
            rule(pt - tick, pt + tick, alpha);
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
    let panel = matches!(glyph, Glyph::Details | Glyph::Bottom | Glyph::Right);
    let color = if panel && color == text_color() {
        ink().gamma_multiply(0.8)
    } else {
        color
    };
    let width: f32 = match glyph {
        Glyph::Details | Glyph::Bottom | Glyph::Right => 1.,
        Glyph::Gear | Glyph::Pull | Glyph::Usage | Glyph::Search => 1.05,
        Glyph::Chevron => 0.9,
        _ => 1.15,
    };
    let pen = Stroke::new(width, color);
    let point = |x, y| at + vec2(x, y);
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            pen,
        ));
    };
    let square = || {
        let center = if glyph == Glyph::Hide {
            at - vec2(0.5, 0.5)
        } else {
            at
        };
        let mut frame = egui::epaint::RectShape::stroke(
            Rect::from_center_size(center, vec2(12., 12.)),
            if panel { 1 } else { 2 },
            pen,
            StrokeKind::Middle,
        );
        if panel {
            // Keep the centered one-point strokes symmetric at DPR 1.
            frame.round_to_pixels = Some(false);
        }
        p.add(frame);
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
                (-4.7, -6.),
                (-6., -5.),
                (-6., 5.),
                (-5., 6.),
                (5., 6.),
                (6., 5.),
                (6., 0.),
            ]);
            path(&[
                (-2.55, 2.55),
                (-2.1, 0.5),
                (4.5, -6.1),
                (5.7, -6.4),
                (6.5, -5.6),
                (6.25, -4.55),
                (-0.55, 2.1),
                (-2.55, 2.55),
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
            p.circle_stroke(point(-0.7, -0.7), 5.25, pen);
            path(&[(3., 3.), (6., 6.)]);
        }
        Glyph::Details => {
            square();
            for y in [-8. / 3., 0., 8. / 3.] {
                path(&[(-3., y), (3., y)]);
            }
        }
        Glyph::Bottom => {
            square();
            path(&[(-6., 2.), (6., 2.)]);
        }
        Glyph::Right => {
            square();
            path(&[(2., -6.), (2., 6.)]);
        }
        Glyph::Gear => {
            // Six teeth with a short flat on the tip of each one.
            let tooth = (0..6)
                .flat_map(|i| {
                    let phase =
                        i as f32 * std::f32::consts::FRAC_PI_3 - std::f32::consts::FRAC_PI_2;
                    [(-0.34, 5.), (-0.18, 6.45), (0.18, 6.45), (0.34, 5.)]
                        .map(|(a, r)| at + egui::Vec2::angled(phase + a) * r)
                })
                .collect();
            p.add(Shape::closed_line(tooth, pen));
            p.circle_stroke(at, 2.1, pen);
        }
        Glyph::Pull => {
            for (x, y) in [(-4.5, -4.), (4.5, 4.)] {
                p.circle_stroke(point(x, y), 2., pen);
            }
            path(&[(-4.5, -2.), (-4.5, 6.)]);
            path(&[(0., -4.), (3., -4.), (4.5, -3.), (4.5, 2.)]);
            path(&[(2., -6.), (0., -4.), (2., -2.)]);
        }
        Glyph::Usage => {
            for (x, y) in [(-4.7, 2.), (0., -6.), (4.7, -2.)] {
                path(&[(x, y), (x, 6.)]);
            }
        }
        Glyph::Chevron => path(&[(-1.5, -3.), (1.5, 0.), (-1.5, 3.)]),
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

/// The folder + button names the same project on hover and keyboard focus.
/// Do not expand a fallback, a path, or an unbounded title into a tooltip.
pub(crate) fn project_add_label(project: &Value) -> String {
    let name = project_name(project);
    let title = s(project, "title");
    let id = s(project, "id").trim();
    if project["isScratch"] == true
        || id.is_empty()
        || name.eq_ignore_ascii_case(id)
        || title.len() > 256
        || title.trim() != name
        || !name.chars().any(char::is_alphanumeric)
        || !title
            .chars()
            .all(|c| c.is_alphanumeric() || " -_.+()[]&'·".contains(c))
    {
        return tr("New thread here", "여기에 대화 추가").to_owned();
    }
    if crate::locale::is_ko() {
        format!("{name}에 대화 추가")
    } else {
        format!("New thread in {name}")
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
    let label = initials(name);
    let font = FontId::monospace(if size >= 16. && label.is_ascii() {
        8.25
    } else {
        size * 0.57
    });
    p.text(at, Align2::CENTER_CENTER, label, font, fg);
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

/// The rail uses a 14 pt icon slot. Leave the denser details-menu glyph unchanged.
pub(in crate::inbox) fn card_machine(p: &Painter, at: Pos2, portable: bool) {
    if portable {
        machine(p, at, true);
        return;
    }
    let stroke = Stroke::new(1_f32, muted());
    for dy in [-3.5, 3.5] {
        let c = at + vec2(0., dy);
        // A 14 pt canvas for the two rack slots. Keep the LED subpixel
        // aligned instead of rounding each rectangle independently.
        p.add(Shape::closed_line(
            [
                (-5., -2.3),
                (5., -2.3),
                (5.85, -1.4),
                (5.85, 1.4),
                (5., 2.3),
                (-5., 2.3),
                (-5.85, 1.4),
                (-5.85, -1.4),
            ]
            .map(|(x, y)| c + vec2(x, y))
            .to_vec(),
            stroke,
        ));
        p.circle_filled(c - vec2(3.5, 0.), 0.55, muted());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fork_mark_and_wordmark_have_one_lane_before_filter_and_archive_controls() {
        let logo = TextureId::User(41);
        for (width, dark, waiting, archived, query, expect) in [
            (256., false, false, false, "", true),
            (256., true, true, false, "", true),
            (412., false, false, false, "", true),
            (204., false, true, false, "", false),
            (216., false, true, false, "", false),
            (232., false, true, false, "", true),
            (256., false, false, false, "검색", false),
            (256., true, false, true, "", false),
        ] {
            let ctx = Context::default();
            apply(&ctx, dark, [61, 91, 203]);
            let mut inbox = Inbox::default();
            let shell = json!({"projects":[{"id":"p"}],"threads":[{"id":"t","pendingGuestMessageCount":u8::from(waiting)}]});
            let mut query = query.to_owned();
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                egui::SidePanel::left("threads")
                    .exact_width(width)
                    .frame(egui::Frame::NONE.inner_margin(MARGIN))
                    .show(ctx, |ui| {
                        let header = inbox.sidebar_header(
                            ui,
                            logo,
                            &shell,
                            "p",
                            ListMode {
                                archived,
                                grouped: false,
                            },
                            &mut query,
                        );
                        assert_eq!(header.collapse.rect.center(), egui::pos2(24., 26.));
                        assert_eq!(
                            header.new_thread.rect.center(),
                            egui::pos2(width - 23., 76.)
                        );
                    });
            });
            let mut seen = 0;
            for shape in &output.shapes {
                match &shape.shape {
                    Shape::Mesh(m) if m.texture_id == logo => {
                        assert_eq!(
                            m.calc_bounds(),
                            Rect::from_min_size(egui::pos2(50., 16.), vec2(20., 20.))
                        );
                        seen += 1;
                    }
                    Shape::Text(t) if t.galley.text() == "Athena" => {
                        assert_eq!(t.pos.x, if expect { 74. } else { 49. });
                        assert!(t.pos.x + t.galley.size().x <= shape.clip_rect.right());
                        seen += usize::from(expect);
                    }
                    _ => {}
                }
            }
            assert_eq!(seen, if expect { 2 } else { 0 });
        }
    }
    #[test]
    fn folder_add_label_uses_only_the_visible_project_title() {
        use crate::locale::{Language, activate};
        let label = |title: &str| {
            project_add_label(&json!({"id":"internal", "title":title, "workspaceRoot":"/private"}))
        };
        for (language, expected, generic) in [
            (
                Language::English,
                "New thread in Lab · 분석-2",
                "New thread here",
            ),
            (
                Language::Korean,
                "Lab · 분석-2에 대화 추가",
                "여기에 대화 추가",
            ),
        ] {
            activate(language);
            assert_eq!(label(" Lab · 분석-2 "), expected);
            assert_eq!(
                project_add_label(&json!({"id":"scratch","title":"Lab","isScratch":true})),
                generic
            );
            for bad in [
                "",
                "internal",
                " INTERNAL ",
                "/private",
                r"C:\private",
                "C:private",
                "\tLab",
                "line\nbreak",
                "Lab\u{202e}title",
                &"x".repeat(257),
            ] {
                assert_eq!(label(bad), generic);
            }
        }
    }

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
