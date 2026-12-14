//! Plain completed answer tables use the reply lane rather than a widget-sized
//! striped grid. Geometry is derived from visible text, never from copy formats.
use super::{Label, LayoutJob, Ui};
use crate::theme::{border, heading};
use egui::{Align, FontId, Layout, Stroke, vec2};

const GAP: f32 = 24.;
const CAP: f32 = 384.;
const MIN: f32 = 38.;
const SIZE: f32 = 14.;
const LEADING: f32 = 21.;

#[derive(Clone, Copy)]
struct Column {
    word: f32,
    natural: f32,
}

impl Default for Column {
    fn default() -> Self {
        Self {
            word: MIN,
            natural: MIN,
        }
    }
}

fn fit(columns: &[Column], lane: f32) -> Vec<f32> {
    let room = (lane - GAP * columns.len().saturating_sub(1) as f32).max(0.);
    let minimum = columns.iter().map(|c| c.word).sum::<f32>();
    let ideal = columns.iter().map(|c| c.natural).sum::<f32>();
    // Back off to word widths before using the horizontal scroller.
    // Wider lanes distribute spare space in proportion to intrinsic widths.
    let mut used = 0.;
    let mut left = 0.;
    columns
        .iter()
        .map(|col| {
            let span = if room <= minimum {
                col.word
            } else if room >= ideal {
                col.natural * room / ideal
            } else {
                col.word + (room - minimum) * (col.natural - col.word) / (ideal - minimum)
            };
            used += span;
            let right = f32::floor(used);
            let width = right - left;
            left = right;
            width
        })
        .collect()
}

pub(super) struct Plan {
    widths: Vec<f32>,
    faces: [FontId; 2],
}

impl Plan {
    pub(super) fn for_lane(ui: &Ui, rows: &[Vec<LayoutJob>]) -> Option<Self> {
        let lane = ui.available_width();
        let n = rows.first()?.len();
        if !(1..=16).contains(&n)
            || rows.len() > 512 / n
            || !lane.is_finite()
            || !(80.0..=4096.).contains(&lane)
            || rows.iter().any(|r| r.len() != n)
            || rows
                .iter()
                .flatten()
                .map(|cell| cell.text.len())
                .sum::<usize>()
                > 16 * 1024
        {
            return None;
        }
        let faces = [
            heading::font(ui.painter(), SIZE, true),
            heading::font(ui.painter(), SIZE, false),
        ];
        let mut columns = vec![Column::default(); n];
        ui.fonts_mut(|fonts| {
            for (i, row) in rows.iter().enumerate() {
                let face = &faces[usize::from(i != 0)];
                for (col, cell) in columns.iter_mut().zip(row) {
                    let mut word = 0_f32;
                    let mut longest = 0_f32;
                    let mut width = 0_f32;
                    for c in cell.text.chars() {
                        let glyph = fonts.glyph_width(face, c);
                        width += glyph;
                        if c.is_whitespace() {
                            word = 0.;
                        } else {
                            word += glyph;
                            longest = longest.max(word);
                        }
                        if longest >= CAP {
                            break;
                        }
                    }
                    col.word = col.word.max((longest.ceil() + 2.).min(CAP));
                    col.natural = col.natural.max((width.ceil() + 2.).min(CAP));
                }
            }
        });
        Some(Self {
            widths: fit(&columns, lane),
            faces,
        })
    }
    pub(super) fn show(self, ui: &mut Ui, rows: Vec<Vec<LayoutJob>>) {
        let full =
            self.widths.iter().sum::<f32>() + GAP * self.widths.len().saturating_sub(1) as f32;
        ui.set_width(full);
        ui.spacing_mut().item_spacing.y = 0.;
        for (i, row) in rows.into_iter().enumerate() {
            let pad = if i == 0 { 9. } else { 7. };
            let face = &self.faces[usize::from(i != 0)];
            ui.add_space(pad);
            let rect = ui
                .horizontal_top(|row_ui| {
                    row_ui.spacing_mut().item_spacing.x = GAP;
                    for (width, mut job) in self.widths.iter().copied().zip(row) {
                        for section in &mut job.sections {
                            section.format.font_id = face.clone();
                            section.format.line_height = Some(LEADING);
                            section.format.extra_letter_spacing = 0.;
                        }
                        row_ui.allocate_ui_with_layout(
                            vec2(width, 0.),
                            Layout::top_down(Align::Min),
                            |child| {
                                child.set_width(width);
                                child.set_min_height(LEADING);
                                child.add(Label::new(job).wrap());
                            },
                        );
                    }
                })
                .response
                .rect;
            ui.add_space(pad + 1.);
            ui.painter().hline(
                rect.left()..=rect.right(),
                rect.bottom() + pad + 0.5,
                Stroke::new(1_f32, border().gamma_multiply(0.6)),
            );
        }
    }
}

#[cfg(test)]
mod tests;
