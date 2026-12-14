//! Per-table plain-text exports for completed, verifiable timeline replies.
//! Never interpret HTML, path controls, links, media or an unfinished stream.
use super::{LayoutJob, Ui, code_gesture, tr};
use egui::{Id, Popup, Response};
use pulldown_cmark::Alignment;

type Row = Vec<LayoutJob>;

const MAX_BYTES: usize = 64 * 1024;
const MAX_CELLS: usize = 2048;
const MAX_PADDING: usize = 256 * 1024;

pub(super) struct Menu {
    id: Id,
    csv: bool,
    chat: bool,
    ready: Option<Payload>,
}

struct Payload {
    markdown: String,
    csv: Option<String>,
    chat: Option<String>,
}

fn spreadsheet_value(s: &str) -> bool {
    let first =
        s.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '\u{feff}' | '\u{200b}'));
    if first.starts_with(['+', '-']) {
        return first.trim_end().parse::<f64>().is_ok_and(f64::is_finite);
    }
    !first.starts_with(['=', '@', '＝', '＋', '－', '＠'])
}

fn prose(text: &str) -> String {
    let mut result = String::new();
    let mut last = None;
    let mut chars = text.trim().chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let escape = match c {
            '|' | '[' | '`' => true,
            '*' => {
                !(last.is_some_and(char::is_whitespace) && next.is_some_and(char::is_whitespace))
            }
            '_' => {
                !(last.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric))
            }
            '<' => next.is_some_and(|d| d.is_ascii_alphabetic() || matches!(d, '/' | '!' | '?')),
            '~' => next == Some('~') || last == Some('~'),
            '\\' => next.is_none_or(|d| d.is_ascii_punctuation()),
            '&' => {
                next.is_some_and(|d| d == '#' || d.is_ascii_alphanumeric())
                    && chars
                        .clone()
                        .take_while(|d| *d == '#' || d.is_ascii_alphanumeric() || *d == ';')
                        .any(|d| d == ';')
            }
            _ => false,
        };
        if escape {
            result.push('\\');
        }
        result.push(c);
        last = Some(c);
    }
    result
}

fn flat(cell: &str) -> String {
    cell.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn csv_value(cell: &str) -> String {
    let value = flat(cell);
    if value.contains(['"', ',']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

fn markdown(rows: &[Row], align: &[Alignment]) -> String {
    let mut lines = Vec::with_capacity(rows.len() + 1);
    for (n, row) in rows.iter().enumerate() {
        lines.push(format!(
            "| {} |",
            row.iter()
                .map(|c| prose(&c.text))
                .collect::<Vec<_>>()
                .join(" | ")
        ));
        if n == 0 {
            let separators = align
                .iter()
                .map(|a| match a {
                    Alignment::Center => ":---:",
                    Alignment::Right => "---:",
                    _ => "---",
                })
                .collect::<Vec<_>>();
            lines.push(format!("| {} |", separators.join(" | ")));
        }
    }
    lines.join("\n")
}

fn comma(rows: &[Row]) -> String {
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|c| csv_value(&c.text))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// No grapheme/emoji dependency in this target. Expose the aligned chat
// flavor only for the subset whose display widths are unambiguous.
fn width(text: &str) -> Option<usize> {
    text.chars().try_fold(0, |n, c| {
        Some(
            n + match c {
                ' '..='~' => 1,
                '\u{3041}'..='\u{3096}'
                | '\u{30a1}'..='\u{30fa}'
                | '\u{3400}'..='\u{4dbf}'
                | '\u{4e00}'..='\u{9fff}'
                | '\u{ac00}'..='\u{d7a3}' => 2,
                _ => return None,
            },
        )
    })
}

fn chat_widths(rows: &[Row], cols: usize) -> Option<Vec<usize>> {
    let mut widths = vec![1; cols];
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            if cell.text.contains('`') {
                return None;
            }
            *w = (*w).max(width(&flat(&cell.text))?);
        }
    }
    ((2 * cols + widths.iter().sum::<usize>()) * (rows.len() + 1) <= MAX_PADDING).then_some(widths)
}

fn aligned(rows: &[Row], align: &[Alignment], widths: &[usize]) -> String {
    let mut lines = vec![String::from("```")];
    for (n, row) in rows.iter().enumerate() {
        let line = row
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let text = flat(&c.text);
                let gap = widths[i].saturating_sub(width(&text).unwrap_or_default());
                let left = match align[i] {
                    Alignment::Right => gap,
                    Alignment::Center => gap / 2,
                    _ => 0,
                };
                format!("{}{}{}", " ".repeat(left), text, " ".repeat(gap - left))
            })
            .collect::<Vec<_>>()
            .join("  ");
        lines.push(line.trim_end().to_owned());
        if n == 0 {
            lines.push(
                widths
                    .iter()
                    .map(|&w| "-".repeat(w))
                    .collect::<Vec<_>>()
                    .join("  "),
            );
        }
    }
    lines.push(String::from("```"));
    lines.join("\n")
}

// A button is never carried across a repaint gap. A key event, wheel or
// composition during a held click poisons the gesture through release.
fn pressed(ui: &Ui, r: &Response, owner: Id) -> bool {
    let pass = ui.ctx().cumulative_pass_nr();
    let held = r.is_pointer_button_down_on();
    let visible = ui.clip_rect().contains(r.rect.center()) && r.enabled();
    let clean = ui.input(code_gesture);
    let slot = r.id.with("table-gesture");
    let same = ui.data_mut(|d| {
        let same = d
            .get_temp::<(Id, u64, bool)>(slot)
            .is_some_and(|(previous, last, blocked)| {
                previous == owner && last.checked_add(1) == Some(pass) && !blocked
            });
        d.insert_temp(slot, (owner, pass, !visible || held && (!same || !clean)));
        same
    });
    visible
        && same
        && clean
        && r.clicked()
        && !ui.input(|i| i.pointer.any_down())
        && (!r.clicked_by(egui::PointerButton::Primary)
            || r.interact_pointer_pos()
                .is_some_and(|p| r.interact_rect.contains(p)))
}

impl Menu {
    pub(super) fn prepare(ui: &Ui, owner: Id, rows: &[Row], align: &[Alignment]) -> Option<Self> {
        let cols = align.len();
        if cols == 0
            || cols > 64
            || rows.is_empty()
            || rows.len() > MAX_CELLS / cols
            || rows.iter().any(|row| row.len() != cols)
        {
            return None;
        }
        let mut bytes = 0;
        let mut csv = true;
        for cell in rows.iter().flatten() {
            bytes += cell.text.len();
            if bytes > MAX_BYTES || cell.text.chars().any(|c| c.is_control() && c != '\t') {
                return None;
            }
            csv &= spreadsheet_value(&cell.text);
        }
        let widths = chat_widths(rows, cols);
        let chat = widths.is_some();
        // Even a same-length replacement retaining its timestamp must not
        // finish a gesture belonging to a different table. Scope to the
        // bounded display values; never keep cells in the interaction state.
        let mut id = owner.with(("reply-table-menu", rows.len(), cols, bytes, csv, chat));
        for a in align {
            id = id.with(*a as u8);
        }
        for cell in rows.iter().flatten() {
            id = id.with(&cell.text);
        }
        // LayoutJob is moved into the table below. Do not clone or cache that
        // document. Construct temporary outputs only while this menu is open.
        let ready = Popup::is_id_open(ui.ctx(), id).then(|| Payload {
            markdown: markdown(rows, align),
            csv: csv.then(|| comma(rows)),
            chat: widths.map(|w| aligned(rows, align, &w)),
        });
        Some(Self {
            id,
            csv,
            chat,
            ready,
        })
    }

    pub(super) fn show(self, ui: &mut Ui) {
        let id = self.id;
        let trigger = ui
            .horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small_button(tr("Copy table", "표 복사"))
                })
                .inner
            })
            .inner;
        let present = pressed(ui, &trigger, id);
        if present {
            Popup::toggle_id(ui.ctx(), id);
        }
        if !ui.clip_rect().contains(trigger.rect.center()) || !trigger.enabled() {
            Popup::close_id(ui.ctx(), id);
            return;
        }
        Popup::menu(&trigger).id(id).open_memory(None).show(|ui| {
            let markdown = ui.button(tr("Copy as Markdown", "Markdown으로 복사"));
            let md = pressed(ui, &markdown, id);
            let csv = ui.add_enabled(self.csv, egui::Button::new(tr("Copy as CSV", "CSV로 복사")));
            if !self.csv {
                csv.clone().on_disabled_hover_text(tr(
                    "A cell could be read as a spreadsheet formula.",
                    "수식으로 해석될 수 있는 셀이 있습니다.",
                ));
            }
            let separated = pressed(ui, &csv, id);
            let fenced = self.chat && {
                let response = ui.button(tr("Copy for chat apps", "채팅 앱용으로 복사"));
                pressed(ui, &response, id)
            };
            if let Some(p) = self.ready
                && let Some(text) = match (md, separated, fenced) {
                    (true, false, false) => Some(p.markdown),
                    (false, true, false) => p.csv,
                    (false, false, true) => p.chat,
                    _ => None,
                }
            {
                ui.ctx().copy_text(text);
                ui.close();
            }
        });
    }
}

#[cfg(test)]
mod tests;
