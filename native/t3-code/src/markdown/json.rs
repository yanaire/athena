//! Bounded, stateless coloring for completed JSON fences. Never replace the
//! displayed text with the parsed value: spelling, whitespace and duplicate
//! keys belong to the original code, not to a normalized JSON document.
use super::*;

const LIMIT: usize = 8 * 1024;
const MAX_SECTIONS: usize = 256;

#[derive(Default)]
pub(super) struct Budget {
    attempted: usize,
    bytes: usize,
}

impl Budget {
    pub(super) fn admit(&mut self, info: &str, source: &str, fence: &str) -> bool {
        if self.attempted >= 4 || info.len() > 512 || !is_json(info) {
            return false;
        }
        self.attempted += 1;
        self.bytes = self.bytes.saturating_add(source.len());
        source.len() <= LIMIT
            && self.bytes <= 2 * LIMIT
            && fence.len() <= LIMIT + 512
            && source.lines().count() <= 512
            && closed(fence)
    }
}

fn is_json(info: &str) -> bool {
    info.split_ascii_whitespace().next() == Some("json")
}

// pulldown-cmark also emits an End at EOF. The parser's original byte range
// must include a real closing line, not merely a syntactically complete value.
fn closed(fence: &str) -> bool {
    let Some((first, rest)) = fence.split_once('\n') else {
        return false;
    };
    let Some((_, last)) = rest.rsplit_once('\n') else {
        return false;
    };
    let Some(delimiter @ ('~' | '`')) = first.chars().next() else {
        return false;
    };
    let info = first.trim_start_matches(delimiter);
    let count = first.len() - info.len();
    let close = last.trim_matches([' ', '\t', '\r']);
    count >= 3 && is_json(info) && close.len() >= count && close.trim_matches(delimiter).is_empty()
}

// Pierre highlights/pierre-dark and t3-light (readableSyntaxTheme.ts).
// Keep punctuation in the native foreground; no change to font or emphasis.
fn colored(source: &str, mut style: TextFormat, dark: bool) -> Option<LayoutJob> {
    serde_json::from_str::<serde_json::Value>(source).ok()?;
    let rgb = |light, night| {
        let [r, g, b] = if dark { night } else { light };
        Color32::from_rgb(r, g, b)
    };
    let key = rgb([143, 78, 23], [255, 163, 89]);
    let string = rgb([16, 106, 43], [94, 204, 113]);
    let escape = rgb([11, 104, 91], [97, 213, 192]);
    let scalar = rgb([11, 82, 103], [104, 205, 242]);
    let constant = rgb([115, 91, 2], [255, 212, 82]);
    let mut job = LayoutJob::default();
    let mut push = |span: &str, color| {
        if job.sections.len() >= MAX_SECTIONS {
            return None;
        }
        style.color = color;
        job.append(span, 0., style.clone());
        Some(())
    };
    let mut rest = source.trim_end();
    let plain = |c: char| matches!(c, '{' | '}' | '[' | ']' | ':' | ',') || c.is_ascii_whitespace();
    while !rest.is_empty() {
        let mut len;
        if rest.starts_with('"') {
            // serde checked the spelling. Skip escaped quotes when finding
            // the closing quote; all boundaries are ASCII on valid UTF-8.
            len = 1;
            loop {
                len += rest.get(len..)?.find(['"', '\\'])?;
                if rest.as_bytes()[len] == b'"' {
                    len += 1;
                    break;
                }
                len += 2;
            }
            let color = if rest[len..].trim_start().starts_with(':') {
                key
            } else {
                string
            };
            let mut span = &rest[..len];
            while let Some(i) = span.find('\\') {
                if i > 0 {
                    push(&span[..i], color)?;
                }
                let end = i + if span.as_bytes()[i + 1] == b'u' { 6 } else { 2 };
                push(span.get(i..end)?, escape)?;
                span = span.get(end..)?;
            }
            push(span, color)?;
        } else if rest.starts_with(plain) {
            len = rest.len() - rest.trim_start_matches(plain).len();
            push(&rest[..len], ink())?;
        } else {
            len = rest.find(plain).unwrap_or(rest.len());
            let literal = &rest[..len];
            push(literal, if literal == "null" { constant } else { scalar })?;
        }
        rest = &rest[len..];
    }
    Some(job)
}

pub(super) fn tint(ui: &Ui, source: &str, wrapped: bool, original: &mut LayoutJob) {
    let Some(style) = original.sections.first().map(|s| s.format.clone()) else {
        return;
    };
    let Some(next) = colored(source, style, ui.visuals().dark_mode) else {
        return;
    };
    if original.text != next.text || ui.layout().main_wrap() {
        return;
    }
    // A section boundary resets kerning. Compare both jobs using this
    // ScrollArea's actual label settings, including custom mono faces.
    let width = if wrapped {
        ui.available_width()
    } else {
        f32::INFINITY
    };
    let layout = |mut job: LayoutJob| {
        job.wrap.max_width = width;
        job.halign = ui.layout().horizontal_placement();
        job.justify = ui.layout().horizontal_justify();
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let a = layout(original.clone());
    let b = layout(next.clone());
    if a.rect == b.rect
        && a.intrinsic_size() == b.intrinsic_size()
        && a.rows.len() == b.rows.len()
        && a.rows.iter().zip(&b.rows).all(|(a, b)| {
            a.rect() == b.rect()
                && a.ends_with_newline == b.ends_with_newline
                && a.glyphs == b.glyphs
        })
    {
        *original = next;
    }
}
