//! Decoration only. A title is a label authored in the response, not proof
//! that an entry exists. Never resolve it as a path, link, icon or command.
use super::*;
use egui::{TextStyle, TextWrapMode, WidgetText};

fn safe(value: &str) -> bool {
    !value.trim().is_empty()
        && !value.contains(|c: char| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

// Bare filename hint from MarkdownCodeBlock.logic.ts. Only explicit
// attributes accept spaces, Unicode, or an absolute path.
fn filename(word: &str) -> bool {
    let Some((stem, ext)) = word.rsplit_once('.') else {
        return false;
    };
    let base = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'@');
    stem.bytes().next().is_some_and(base)
        && stem
            .bytes()
            .all(|c| base(c) || matches!(c, b'.' | b'/' | b'-'))
        && !ext.is_empty()
        && ext.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn title(mut meta: &str) -> Option<&str> {
    let mut bare = None;
    while !meta.is_empty() {
        let (token, tail) = meta.split_once(char::is_whitespace).unwrap_or((meta, ""));
        let mut next = tail;
        if let Some((key, first)) = token.split_once('=') {
            // Skip quoted content in unrelated attributes. An unmatched
            // quote in a partial fence is not itself a filename.
            let value = if let Some(q @ ('"' | '\'')) = first.chars().next() {
                let (value, rest) = meta[key.len() + 2..].split_once(q)?;
                if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                    return None;
                }
                next = rest;
                value
            } else {
                first
            };
            if ["title", "file", "filename"]
                .iter()
                .any(|s| key.eq_ignore_ascii_case(s))
            {
                return safe(value).then_some(value);
            }
        } else if bare.is_none() && filename(token) {
            bare = Some(token);
        }
        meta = next.trim_start();
    }
    bare
}

fn parts(info: &str) -> (&str, &str) {
    let info = info.trim_start();
    let (language, meta) = info.split_once(char::is_whitespace).unwrap_or((info, ""));
    let language = if safe(language) {
        language
    } else {
        tr("Code", "코드")
    };
    (language, title(meta.trim_start()).unwrap_or(language))
}

pub(super) fn show(ui: &mut Ui, info: &str, copy: &str) {
    let (language, name) = parts(info);
    let label = |s: &str, width: f32| {
        WidgetText::from(RichText::new(s).size(12.).color(muted())).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            width,
            TextStyle::Body,
        )
    };
    let button = WidgetText::from(copy).into_galley(
        ui,
        Some(TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Button,
    );
    let padding = if ui.visuals().button_frame {
        2. * ui.spacing().button_padding.x
    } else {
        0.
    };
    let remaining =
        (ui.available_width() - button.size().x - padding - ui.spacing().item_spacing.x - 1.)
            .max(0.);
    // Preserve wrap_button's 15pt offset + 10pt radius. Whether it fits
    // beside Copy depends on the language, not a changing title's length.
    let base = label(language, f32::INFINITY).size().x.min(remaining);
    let width = (remaining - 26.).max(base);
    let g = label(name, width);
    // If even the ellipsis won't fit, keep the language rather than
    // displacing the neighboring Wrap button.
    let g = if g.elided && g.size().x > width {
        label(language, remaining)
    } else {
        g
    };
    let response = ui.add(
        Label::new(g)
            .selectable(false)
            .show_tooltip_when_elided(false),
    );
    ui.add_space((base - response.rect.width()).max(0.));
}

#[cfg(test)]
mod tests;
