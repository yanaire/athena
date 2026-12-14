//! Files and the project search palette share the same native matches.
//! Offsets on the wire are UTF-16 code units. Validate them before either
//! rendering the original file line or shortening the palette preview.
use crate::theme;
use egui::{FontSelection, RichText, Ui, WidgetText};
use serde_json::Value;
use std::ops::Range;

pub(crate) enum Index {
    Scalar,
    Byte,
}

pub(crate) struct Line<'a> {
    pub(crate) line: u64,
    pub(crate) text: &'a str,
    pub(crate) offsets: Vec<Range<usize>>,
}

pub(crate) fn decode(row: &Value, index: Index) -> Option<Line<'_>> {
    let line = row["lineNumber"]
        .as_u64()
        .filter(|n| (1..=16_777_216).contains(n))?;
    let text = row["lineContent"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 65536 && !s.contains(['\n', '\0']))?;
    let spans = row["matchRanges"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 512)?;
    let mut scan = text.chars();
    let mut unit = 0;
    let mut pos = 0usize;
    let mut at = |stop: u64| -> Option<usize> {
        while unit < stop {
            let c = scan.next()?;
            unit += c.len_utf16() as u64;
            pos += match index {
                Index::Scalar => 1,
                Index::Byte => c.len_utf8(),
            };
        }
        (unit == stop).then_some(pos)
    };
    let mut offsets = Vec::new();
    for range in spans {
        let start = at(range["start"].as_u64()?)?;
        let end = at(range["end"].as_u64()?)?;
        if start >= end {
            return None;
        }
        offsets.push(start..end);
    }

    Some(Line {
        line,
        text,
        offsets,
    })
}

pub(super) fn label(ui: &Ui, row: &Value, current: bool) -> WidgetText {
    let source =
        |text: &str| WidgetText::from(RichText::new(text).monospace().color(theme::muted()));
    let Some(Line { text, offsets, .. }) = decode(row, Index::Byte) else {
        // A partial or older response may not contain usable positions.
        return source(row["lineContent"].as_str().unwrap_or_default().trim());
    };
    let raw = source(text);
    if !current
        || row["path"].as_str().is_none_or(str::is_empty)
        || text.chars().any(|c| {
            (c != '\t' && c.is_control())
                || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return raw;
    }
    // Keep one selectable, right-elided label with the *entire* line.
    // Never split or normalize its tabs, spaces, or Unicode text.
    let mut job = std::sync::Arc::unwrap_or_clone(raw.into_layout_job(
        ui.style(),
        FontSelection::Default,
        ui.text_valign(),
    ));
    if job.sections.len() != 1 {
        return job.into();
    }
    let Some(mut section) = job.sections.pop() else {
        return job.into();
    };
    let mut spans = offsets.into_iter().peekable();
    let mut cursor = 0;
    let background = ui.visuals().text_color().gamma_multiply(0.18);
    while let Some(mut span) = spans.next() {
        while let Some(next) = spans.next_if(|next| next.start == span.end) {
            span.end = next.end;
        }
        if cursor < span.start {
            section.byte_range = cursor..span.start;
            job.sections.push(section.clone());
        }
        cursor = span.end;
        let mut tint = section.clone();
        tint.byte_range = span;
        tint.format.background = background;
        tint.format.color = theme::ink();
        job.sections.push(tint);
    }
    if cursor < text.len() {
        section.byte_range = cursor..text.len();
        job.sections.push(section);
    }
    job.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input() -> Value {
        json!({"path":"text.rs","lineNumber":82,"lineContent":"\t 한😀끝  ",
      "matchRanges":[{"start":2,"end":3},{"start":3,"end":5}]})
    }

    #[test]
    fn same_utf16_source_drives_both_views_without_splitting_a_surrogate() {
        let mut row = input();
        let panel = decode(&row, Index::Byte).unwrap();
        assert_eq!(panel.offsets, [2..5, 5..9]);
        assert_eq!(decode(&row, Index::Scalar).unwrap().offsets, [2..3, 3..4]);
        for bad in [
            json!({"start":4,"end":5}),
            json!({"start":3,"end":99}),
            json!({"start":2,"end":5}),
            json!({"start":5,"end":5}),
            json!({"start":-1,"end":3}),
        ] {
            row["matchRanges"][1] = bad;
            assert!(decode(&row, Index::Byte).is_none());
            assert!(decode(&row, Index::Scalar).is_none());
        }
    }

    #[test]
    fn file_preview_keeps_original_spaces_tabs_and_a_single_selectable_line() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let job = |row: &Value, current| {
                    label(ui, row, current).into_layout_job(
                        ui.style(),
                        FontSelection::Default,
                        ui.text_valign(),
                    )
                };
                let row = input();
                let j = job(&row, true);
                assert_eq!(j.text, "\t 한😀끝  ");
                assert_eq!(j.sections.len(), 3);
                assert_eq!(&j.text[j.sections[1].byte_range.clone()], "한😀");
                assert_ne!(
                    j.sections[1].format.background,
                    j.sections[0].format.background
                );
                let stale = job(&row, false);
                assert_eq!(stale.text, j.text);
                assert_eq!(stale.sections.len(), 1);
                let mut long = row.clone();
                long["lineContent"] = json!(format!("{}  ", "a".repeat(1024)));
                long["matchRanges"] = json!([{"start":1000,"end":1024}]);
                let j = job(&long, true);
                assert_eq!(j.text.len(), 1026);
                assert_eq!(j.sections[1].byte_range, 1000..1024);
            });
        });
    }
}
