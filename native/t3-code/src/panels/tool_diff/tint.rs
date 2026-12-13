//! A single non-interactive label. Only tint unambiguous complete unified
//! hunks; no file reads, synthesized patch, hidden alternative or path lookup.
use super::*;
use egui::{FontSelection, WidgetText};

#[cfg(test)]
mod tests;

const MAX_BYTES: usize = 8192;
const MAX_LINES: usize = 256;

fn range(text: &str) -> Option<(usize, usize)> {
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    let number = |s: &str| {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<usize>().ok()
    };
    let count = number(count)?;
    // Empty ranges refer to the line *before* the insertion/deletion.
    let offset = number(start)?.checked_sub(usize::from(count != 0))?;
    Some((offset, count))
}

fn classify(item: &Value, text: &str) -> Option<Vec<u8>> {
    if text.len() > MAX_BYTES
        || text.lines().count() > MAX_LINES
        || text.lines().any(|line| {
            line.chars().any(|c| {
                (c != '\t' && c.is_control())
                    || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        })
        || item
            .get("changes")
            .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
        || ["truncated", "streaming", "detailOmitted"]
            .iter()
            .any(|k| item.get(*k).is_some_and(|v| v != false))
    {
        return None;
    }
    let path = value(item, "fileName")?;
    if path.len() > MAX_BYTES || path.chars().any(char::is_control) {
        return None;
    }
    let mut lines = text.lines().peekable();
    let mut tones = Vec::new();
    if lines.peek()?.starts_with("--- ") {
        for (prefix, side) in [("--- ", "a/"), ("+++ ", "b/")] {
            let file = lines.next()?.strip_prefix(prefix)?;
            if file != path && file.strip_prefix(side) != Some(path) {
                return None;
            }
            tones.push(b' ');
        }
    }
    let (mut old_end, mut new_end) = (0, 0);
    while let Some(line) = lines.next() {
        let (header, name) = line.strip_prefix("@@ -")?.split_once(" @@")?;
        if !name.is_empty() && !name.starts_with(' ') {
            return None;
        }
        let (old, new) = header.split_once(" +")?;
        let (from, mut before) = range(old)?;
        let (to, mut after) = range(new)?;
        if from.checked_sub(old_end)? != to.checked_sub(new_end)? {
            return None;
        }
        old_end = from.checked_add(before)?;
        new_end = to.checked_add(after)?;
        tones.push(b' ');
        let mut changed = false;
        while before != 0 || after != 0 {
            let line = lines.next()?;
            // A second file header is ambiguous even if it fits the counts.
            if line.starts_with("--- ") || line.starts_with("+++ ") {
                return None;
            }
            let sign = *line.as_bytes().first()?;
            match sign {
                b'-' => before = before.checked_sub(1)?,
                b'+' => after = after.checked_sub(1)?,
                b' ' => {
                    before = before.checked_sub(1)?;
                    after = after.checked_sub(1)?;
                }
                _ => return None,
            }
            changed |= sign != b' ';
            tones.push(sign);
        }
        if !changed {
            return None;
        }
    }
    tones.iter().any(|&s| s != b' ').then_some(tones)
}

pub(super) fn label(ui: &Ui, item: &Value, text: &str, candidate: bool) -> WidgetText {
    let raw = WidgetText::from(RichText::new(text).monospace());
    if !candidate {
        return raw;
    }
    let Some(tones) = classify(item, text) else {
        return raw;
    };
    let mut job = std::sync::Arc::unwrap_or_clone(raw.into_layout_job(
        ui.style(),
        FontSelection::Default,
        ui.text_valign(),
    ));
    let Some(mut section) = job.sections.pop() else {
        return job.into();
    };
    let base = section.format.color;
    let mut start = 0;
    for (line, sign) in text.split_inclusive('\n').zip(tones) {
        section.byte_range = start..start + line.len();
        section.format.color = match sign {
            b'+' => success(),
            b'-' => error_color(),
            _ => base,
        };
        job.sections.push(section.clone());
        start += line.len();
    }
    job.into()
}
