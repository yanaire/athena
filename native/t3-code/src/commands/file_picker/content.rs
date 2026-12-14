//! In-project line search is a palette mode, not a directory transition.
//! It shares only the read-only request serial and the final explicit Read
//! with Go to file. Results live for this palette visit, never in Settings.
use super::{Entry, Gesture, Results, theme, tr, valid};
use egui::{Align2, FontId, Response, RichText, Sense, Ui, vec2};
use serde_json::{Value, json};
use std::collections::HashSet;

const LIMIT: usize = 500;
const WINDOW: usize = 100;

#[derive(Default)]
pub(super) struct Search {
    case: bool,
    whole: bool,
    regex: bool,
    fallback: bool,
    truncated: bool,
    files: usize,
    visible: usize,
}

pub(super) struct Hit {
    pub(super) line: u64,
    heading: usize,
    snippet: String,
    marks: Vec<std::ops::Range<usize>>,
}

// The native response uses JS (UTF-16) offsets. Refuse split surrogate
// pairs, backwards or overlapping matches. Paint a bounded window around
// the left edge like the original one-line, right-elided preview.
fn hit(row: &Value) -> Option<Hit> {
    let line = row["lineNumber"]
        .as_u64()
        .filter(|n| (1..=16_777_216).contains(n))?;
    let text = row["lineContent"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 65536 && !s.contains(['\n', '\0']))?;
    let spans = row["matchRanges"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 512)?;
    let mut scan = text.char_indices();
    let mut unit = 0;
    let mut pos = 0usize;
    let mut at = |stop: u64| -> Option<usize> {
        while unit < stop {
            let (_, c) = scan.next()?;
            unit += c.len_utf16() as u64;
            pos += 1;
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
    let mut chars = text.chars().peekable();
    let mut snippet = String::new();
    let mut bytes = Vec::with_capacity(257);
    for ch in chars.by_ref().take(256) {
        bytes.push(snippet.len());
        snippet.push(
            if (ch != '\t' && ch.is_control())
                || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            {
                '�'
            } else {
                ch
            },
        );
    }
    bytes.push(snippet.len());
    if chars.peek().is_some() {
        snippet.push('…');
    }
    let mut marks: Vec<std::ops::Range<usize>> = Vec::new();
    for range in offsets
        .into_iter()
        .take_while(|r| r.start < bytes.len() - 1)
    {
        let start = bytes[range.start];
        let end = bytes[range.end.min(bytes.len() - 1)];
        if let Some(last) = marks.last_mut().filter(|r| r.end == start) {
            last.end = end;
        } else {
            marks.push(start..end);
        }
    }
    Some(Hit {
        line,
        heading: 0,
        snippet,
        marks,
    })
}

impl Search {
    pub(super) fn request(&self, cwd: &str, query: &str) -> Value {
        json!({"cwd":cwd,"query":query,"limit":LIMIT,"caseSensitive":self.case,
            "wholeWord":self.whole,"useRegex":self.regex})
    }

    pub(super) fn rows(&mut self, data: &Value) -> Option<Vec<Entry>> {
        let rows = data["matches"].as_array().filter(|r| r.len() <= LIMIT)?;
        let truncated = data["truncated"].as_bool()?;
        let fallback = match &data["regexFallbackError"] {
            Value::Null => false,
            Value::String(_) if self.regex => true,
            _ => return None,
        };
        let mut seen = HashSet::new();
        // Native find_contents walks a file once and emits one row per
        // matching line. Preserve its order; never sort a target by a label.
        let mut entries: Vec<Entry> = Vec::with_capacity(rows.len());
        let mut first = 0;
        for row in rows {
            let path = row["path"].as_str().filter(|s| valid(s))?;
            let mut found = hit(row)?;
            if let Some(last) = entries.last().filter(|item| item.path == path) {
                if last.hit.as_ref()?.line >= found.line {
                    return None;
                }
                entries[first].hit.as_mut()?.heading += 1;
            } else {
                if !seen.insert(path) {
                    return None;
                }
                first = entries.len();
                found.heading = 1;
            }
            entries.push(Entry {
                path: path.to_owned(),
                name: path.rfind('/').map_or(0, |i| i + 1),
                hit: Some(found),
            });
        }
        self.truncated = truncated;
        self.fallback = fallback;
        self.files = seen.len();
        self.visible = WINDOW;
        Some(entries)
    }

    pub(super) fn options(&mut self, ui: &mut Ui, gesture: Gesture) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for (name, tip, flag) in [
                ("Aa", tr("Match case", "대/소문자 구분"), &mut self.case),
                (
                    "ab",
                    tr("Match whole word", "단어 단위로 일치"),
                    &mut self.whole,
                ),
                (
                    ".*",
                    tr("Use regular expression", "정규식 사용"),
                    &mut self.regex,
                ),
            ] {
                let text = if name == "ab" {
                    RichText::new(name).underline()
                } else {
                    RichText::new(name)
                };
                let r = ui.add(
                    egui::Button::new(text)
                        .selected(*flag)
                        .min_size(vec2(27., 20.)),
                );
                r.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Checkbox,
                        ui.is_enabled(),
                        *flag,
                        tip,
                    )
                });
                if r.clicked()
                    && matches!(
                        gesture,
                        Gesture::Up
                            | Gesture::Click
                            | Gesture::Key(egui::Key::Enter | egui::Key::Space)
                    )
                {
                    *flag = !*flag;
                    changed = true;
                }
                r.on_hover_text(tip);
            }
        });
        changed
    }

    pub(super) fn status(&self, ui: &mut Ui, state: &Results, blank: bool) {
        let msg = match state {
            Results::TooLong => {
                tr("Use up to 256 characters.", "256자 이내로 입력해 주세요.").to_owned()
            }
            Results::New if blank => tr(
                "Type to search across your project.",
                "입력하여 프로젝트 전체를 검색하세요.",
            )
            .to_owned(),
            Results::New | Results::Loading(_) => tr("Searching…", "검색하는 중…").to_owned(),
            Results::Failed => tr(
                "Could not search this workspace.",
                "작업 공간에서 파일을 찾지 못했습니다.",
            )
            .to_owned(),
            Results::Ready(_, _) if self.fallback => tr(
                "Invalid regular expression. Showing plain text matches instead.",
                "정규식을 해석할 수 없어 일반 텍스트로 검색했습니다.",
            )
            .to_owned(),
            Results::Ready(_, rows) if rows.is_empty() => {
                tr("No results found.", "결과가 없습니다.").to_owned()
            }
            Results::Ready(_, rows) => {
                let n = rows.len();
                let files = self.files;
                if crate::locale::is_ko() {
                    format!(
                        "파일 {files}개에서 결과 {n}개{}",
                        if self.truncated { " 이상" } else { "" }
                    )
                } else {
                    format!(
                        "{n}{} result{} in {files} file{}",
                        if self.truncated { "+" } else { "" },
                        if n == 1 && !self.truncated { "" } else { "s" },
                        if files == 1 { "" } else { "s" }
                    )
                }
            }
        };
        let alert = matches!(state, Results::Failed | Results::TooLong)
            || self.fallback && matches!(state, Results::Ready(..));
        let color = if alert {
            theme::error_color()
        } else {
            theme::muted()
        };
        ui.add(
            egui::Label::new(RichText::new(msg).size(12.).color(color))
                .selectable(false)
                .wrap(),
        );
    }

    pub(super) fn window(&mut self, cursor: usize, total: usize) -> usize {
        if cursor >= self.visible {
            self.visible = cursor + WINDOW;
        }
        self.visible.min(total)
    }

    pub(super) fn more(&mut self, ui: &Ui, total: usize) {
        if self.visible < total && ui.next_widget_position().y <= ui.clip_rect().bottom() + 28. {
            self.visible += WINDOW;
            ui.ctx().request_repaint();
        }
    }
}

pub(super) const ROW_HEIGHT: f32 = 28.;

/// Paint the preceding file title as the next one comes into view. Use
/// actual row bounds rather than multiplying line heights: rounding can
/// accumulate during a long scroll at fractional desktop scale factors.
#[derive(Default)]
pub(super) struct Pinned<'a> {
    file: Option<(&'a Entry, usize, egui::Rect)>,
}

impl<'a> Pinned<'a> {
    fn next(&mut self, ui: &Ui, item: &'a Entry, count: usize, bounds: egui::Rect) {
        self.flush(ui, Some(bounds.top()));
        let clip = ui.clip_rect();
        if bounds.top() < clip.top() && clip.height() >= ROW_HEIGHT * 2. {
            self.file = Some((
                item,
                count,
                bounds.translate(vec2(0., clip.top() - bounds.top())),
            ));
        } else {
            Self::paint_title(ui, item, count, bounds);
        }
    }

    pub(super) fn flush(&mut self, ui: &Ui, next_top: Option<f32>) {
        if let Some((item, count, mut rect)) = self.file.take() {
            if let Some(y) = next_top {
                rect = rect.translate(vec2(0., (y - rect.bottom()).min(0.)));
            }
            Self::paint_title(ui, item, count, rect);
        }
    }

    fn paint_title(ui: &Ui, item: &Entry, count_label: usize, box_: egui::Rect) {
        if ui.is_rect_visible(box_) {
            let p = ui.painter().with_clip_rect(box_.intersect(ui.clip_rect()));
            let right = box_.right_center() - vec2(7., 0.);
            let count = p.text(
                right,
                Align2::RIGHT_CENTER,
                count_label.to_string(),
                FontId::proportional(12.),
                theme::muted(),
            );
            let origin = box_.left_center() + vec2(11., 0.);
            theme::icon(ui, origin, theme::Icon::Files, theme::muted());
            let mut job = egui::text::LayoutJob::simple_singleline(
                item.path[item.name..].to_owned(),
                theme::heading::font(&p, 13., true),
                theme::ink(),
            );
            if item.name != 0 {
                let mut normal = job.sections[0].format.clone();
                normal.font_id = theme::heading::font(&p, 12., false);
                normal.color = theme::muted();
                job.append(&item.path[..item.name - 1], 9., normal);
            }
            paint(&p, job, origin + vec2(14., 0.), count.left() - 6.);
        }
    }
}

impl Hit {
    pub(super) fn show<'a>(
        &self,
        ui: &mut Ui,
        item: &'a Entry,
        active: bool,
        pinned: &mut Pinned<'a>,
    ) -> Response {
        if self.heading > 0 {
            let (box_, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
            pinned.next(ui, item, self.heading, box_);
        }
        // This Ui belongs to exactly one result; clipping it also excludes the
        // covered pixels from hover and pointer clicks without adding a widget.
        if let Some((_, _, pin)) = pinned.file {
            let mut clip = ui.clip_rect();
            clip.min.y = pin.bottom();
            ui.set_clip_rect(clip);
        }
        let (rect, r) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("{}:{} {}", item.path, self.line, self.snippet),
            )
        });
        // Do not leave a sliver of the previous line under the pinned
        // heading when the row's center is already outside its hit area.
        if ui.is_rect_visible(rect) && r.interact_rect.contains(rect.center()) {
            let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            if active || r.hovered() {
                p.rect_filled(
                    rect,
                    5,
                    if active {
                        theme::pale()
                    } else {
                        theme::hover_fill()
                    },
                );
            }
            let left = rect.left_center();
            let digits = self.line.to_string();
            let num = p.text(
                left + vec2((8. + digits.len() as f32 * 7.6).max(43.), 0.),
                Align2::RIGHT_CENTER,
                digits,
                FontId::monospace(12.),
                theme::muted(),
            );
            let normal = egui::TextFormat {
                font_id: FontId::monospace(12.),
                color: theme::ink(),
                ..Default::default()
            };
            let strong = egui::TextFormat {
                background: ui.visuals().text_color().gamma_multiply(0.18),
                ..normal.clone()
            };
            let mut job = egui::text::LayoutJob {
                break_on_newline: false,
                ..Default::default()
            };
            let mut from = 0;
            for span in &self.marks {
                if span.start > from {
                    job.append(&self.snippet[from..span.start], 0., normal.clone());
                }
                job.append(&self.snippet[span.clone()], 0., strong.clone());
                from = span.end;
            }
            if from < self.snippet.len() {
                job.append(&self.snippet[from..], 0., normal);
            }
            paint(
                &p,
                job,
                num.right_center() + vec2(12., 0.),
                rect.right() - 6.,
            );
        }
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

fn paint(p: &egui::Painter, mut job: egui::text::LayoutJob, left: egui::Pos2, end: f32) {
    job.wrap.max_width = (end - left.x).max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.galley(left - vec2(0., galley.size().y * 0.5), galley, theme::ink());
}

#[cfg(test)]
mod tests;
