//! A tint behind one unambiguous, short inline literal. No parsed copy
//! text, split text runs, extra widget, link action, or persisted state.
use egui::{Align, Galley, Shape, Ui};
use std::{ops::Range, sync::Arc};

fn inner(text: &str) -> Option<Range<usize>> {
    if text.len() > 1024 || text.starts_with("    ") || !text.contains('`') {
        return None;
    }
    let (left, rest) = text.split_once('`')?;
    let (code, right) = rest.split_once('`')?;
    // Limit the envelope to plain prose, with a final period allowed.
    // Never guess at escapes, other syntax, paths or URL-like tokens.
    let tail = right.strip_suffix('.').unwrap_or(right);
    let prose = |c: char| {
        c.is_alphanumeric()
            || matches!(
                c,
                ' ' | ',' | '?' | '!' | '。' | '，' | '？' | '！' | '😀'..='🙏'
            )
    };
    let symbol = |c: char| {
        c.is_alphanumeric()
            || matches!(c, ' ' | '_' | '-' | '+' | '*' | '[' | ']' | '(' | ')' | '=')
    };
    if !left.chars().chain(tail.chars()).all(prose)
        || code.len() > 128
        || code.trim() != code
        || !code.chars().all(symbol)
        || !code.chars().any(char::is_alphanumeric)
    {
        return None;
    }
    let start = left.chars().count() + 1;
    Some(start..start + code.chars().count())
}

// Only the exact one-line branch of fold::show can take this path.
// Reuse its label and alignment, inserting a paint slot rather than
// changing font sections (which could change kerning and selection).
pub(super) fn show(ui: &mut Ui, body: &Arc<Galley>) -> bool {
    let [row] = body.rows.as_slice() else {
        return false;
    };
    if body.elided || body.size().y > 176. {
        return false;
    }
    let Some(range) = inner(body.text()) else {
        return false;
    };
    if !row
        .glyphs
        .iter()
        .map(|glyph| glyph.chr)
        .eq(body.text().chars())
    {
        return false;
    }
    let left = row.glyphs[range.start].pos.x;
    let right = row.glyphs[range.end].pos.x;
    if left >= right {
        return false;
    }
    let slot = ui.painter().add(Shape::Noop);
    let response = ui.label(body.clone());
    let rect = ui
        .layout()
        .align_size_within_rect(body.size(), response.rect);
    let x = match body.job.halign {
        Align::LEFT => rect.left(),
        Align::Center => rect.center().x,
        Align::RIGHT => rect.right(),
    } + row.pos.x;
    let area = egui::Rect::from_x_y_ranges(x + left..=x + right, rect.y_range());
    let fill = ui.visuals().text_color().gamma_multiply(0.10);
    ui.painter().set(slot, Shape::rect_filled(area, 3., fill));
    true
}

#[cfg(test)]
mod tests;
