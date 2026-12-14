//! A presentation-only heading for top-level GitHub alerts in completed
//! replies. The quote and its body, search, selection and actions stay native.
use crate::locale::tr;
use egui::{Color32, FontSelection, Painter, Pos2, Rect, Shape, Stroke, Ui, vec2};
use pulldown_cmark::BlockQuoteKind as Kind;

pub(super) fn marker(kind: Kind, quote: &str) -> bool {
    // Parser kind *and* an isolated marker. Never infer an alert from a
    // matching substring of an ordinary quote, HTML or an inline sibling.
    let line = quote.split(['\r', '\n']).next().unwrap_or_default();
    let Some(raw) = line.trim_start_matches(' ').strip_prefix('>') else {
        return false;
    };
    let expected = match kind {
        Kind::Note => "[!NOTE]",
        Kind::Tip => "[!TIP]",
        Kind::Important => "[!IMPORTANT]",
        Kind::Warning => "[!WARNING]",
        Kind::Caution => "[!CAUTION]",
    };
    raw.strip_prefix(' ')
        .unwrap_or(raw)
        .eq_ignore_ascii_case(expected)
}

fn style(kind: Kind, dark: bool) -> (&'static str, Color32, Color32) {
    // ChatMarkdown's blue/emerald/purple/amber/red. Use the stronger light
    // emerald and amber text tones for 4.5:1 contrast on the native surfaces.
    let (title, light, night) = match kind {
        Kind::Note => (tr("Note", "참고"), [21, 93, 252], [81, 162, 255]),
        Kind::Tip => (tr("Tip", "팁"), [0, 153, 102], [0, 212, 146]),
        Kind::Important => (tr("Important", "중요"), [152, 16, 250], [194, 122, 255]),
        Kind::Warning => (tr("Warning", "경고"), [225, 113, 0], [254, 154, 0]),
        Kind::Caution => (tr("Caution", "주의"), [231, 0, 11], [255, 100, 103]),
    };
    let [r, g, b] = if dark { night } else { light };
    let icon = Color32::from_rgb(r, g, b);
    let text = match (dark, kind) {
        (false, Kind::Tip) => Color32::from_rgb(0, 122, 85),
        (false, Kind::Warning) => Color32::from_rgb(187, 77, 0),
        _ => icon,
    };
    (title, icon, text)
}

pub(super) fn heading(ui: &mut Ui, kind: Kind, quote: &str) {
    if !marker(kind, quote) || ui.layout().main_dir != egui::Direction::TopDown {
        return;
    }
    let bounds = ui.available_rect_before_wrap();
    let width = bounds.width();
    if width < 20. || !bounds.min.is_finite() {
        return;
    }
    let (title, ink, text) = style(kind, ui.visuals().dark_mode);
    let font = FontSelection::Default.resolve(ui.style());
    let painter = ui.painter();
    let mut label = painter.layout_no_wrap(title.to_owned(), font.clone(), text);
    // Prefer the full label over an icon at compact widths.
    let icon = label.size().x + 34. <= width;
    let inset = if icon { 34. } else { 9. };
    if label.size().x + inset > width {
        label = painter.layout(title.to_owned(), font, text, width - inset);
        if label.elided || label.size().x + inset > width {
            return;
        }
    }
    let height = label.size().y.max(16.);
    let header = Rect::from_min_size(bounds.min, vec2(inset + label.size().x, height));
    if ui.is_rect_visible(header) {
        painter.rect_filled(Rect::from_min_size(header.min, vec2(2., height)), 0., ink);
        if icon {
            glyph(painter, header.left_center() + vec2(21., 0.), kind, ink);
        }
        let pos = header.min + vec2(inset, (height - label.size().y) / 2.);
        painter.galley(pos, label, text);
    }
    // Allocate no widget or auto ID; the next selectable label is still
    // the first actual paragraph, as before.
    ui.expand_to_include_rect(header);
    ui.add_space(height + 4.);
}

fn glyph(p: &Painter, center: Pos2, kind: Kind, color: Color32) {
    let s = Stroke::new(1.25_f32, color);
    let at = |x, y| center + vec2(x, y);
    match kind {
        Kind::Note => {
            p.circle_stroke(center, 6., s);
            p.circle_filled(at(0., -2.7), 0.8, color);
            p.line_segment([at(0., -0.5), at(0., 3.)], s);
            return;
        }
        Kind::Tip => {
            p.circle_stroke(at(0., -1.7), 4.25, s);
            p.line_segment([at(-2., 4.), at(2., 4.)], s);
            p.line_segment([at(-1., 6.), at(1., 6.)], s);
            return;
        }
        Kind::Important => {
            p.add(Shape::closed_line(
                vec![
                    at(-6., -5.5),
                    at(6., -5.5),
                    at(6., 4.5),
                    at(-2., 4.5),
                    at(-6., 6.5),
                ],
                s,
            ));
        }
        Kind::Warning => {
            p.add(Shape::closed_line(
                vec![at(0., -6.), at(6., 5.5), at(-6., 5.5)],
                s,
            ));
        }
        Kind::Caution => {
            p.add(Shape::closed_line(
                vec![
                    at(-2.5, -6.),
                    at(2.5, -6.),
                    at(6., -2.5),
                    at(6., 2.5),
                    at(2.5, 6.),
                    at(-2.5, 6.),
                    at(-6., 2.5),
                    at(-6., -2.5),
                ],
                s,
            ));
        }
    }
    let y = if kind == Kind::Warning { 1. } else { 0. };
    p.line_segment([at(0., y - 2.7), at(0., y + 0.4)], s);
    p.circle_filled(at(0., y + 2.5), 0.75, color);
}

#[cfg(test)]
mod tests;
