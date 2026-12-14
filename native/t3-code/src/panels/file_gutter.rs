//! Display-only line numbers. The original TextEdit remains the only widget,
//! so its cursor, undo, accessibility text and copied content exclude the gutter.
use egui::{Margin, Rect, TextStyle, Ui, pos2, text_edit::TextEditOutput};

pub(super) fn reserve(ui: &Ui, available: f32, lines: usize, margin: &mut Margin) -> Option<Rect> {
    // A fractional point left over from panel layout isn't usable text width.
    if available < 246. {
        return None;
    }
    let digits = lines.max(10).ilog10() as usize + 1;
    let sample = ui.painter().layout_no_wrap(
        "8".repeat(digits),
        TextStyle::Monospace.resolve(ui.style()),
        ui.visuals().weak_text_color(),
    );
    let width = (sample.size().x + 10.).ceil();
    if width > f32::from(i8::MAX - margin.left) || available - width < 200. {
        return None;
    }
    margin.left += width as i8;
    let mut column = ui.available_rect_before_wrap();
    column.max.x = column.left() + width;
    Some(column)
}

pub(super) fn paint(ui: &Ui, edit: &TextEditOutput, mut column: Rect, height: f32) {
    column.max.y = column
        .bottom()
        .min(column.top() + height)
        .min(edit.text_clip_rect.bottom());
    column.min.y = column.top().max(edit.text_clip_rect.top());
    if !ui.is_rect_visible(column) {
        return;
    }
    let painter = ui.painter_at(column);
    let clip = painter.clip_rect();
    let font = TextStyle::Monospace.resolve(ui.style());
    let color = ui.visuals().weak_text_color();
    let mut number = 1usize;
    let mut first = true;
    for row in &edit.galley.rows {
        let y = edit.galley_pos.y + row.pos.y;
        if y >= clip.bottom() {
            break;
        }
        if first && y + row.size.y > clip.top() {
            let label = painter.layout_no_wrap(number.to_string(), font.clone(), color);
            let x = column.right() - 5. - label.size().x;
            // An edit in this pass may need an extra digit. Never clip a prefix.
            if x >= clip.left() && column.right() - 5. <= clip.right() {
                painter.galley(pos2(x, y), label, color);
            }
        }
        first = row.ends_with_newline;
        number += usize::from(first);
    }
}

// Reserve the tint before TextEdit draws so its cursor and selection are
// never covered. Keep the existing painter clipping for horizontal scroll.
pub(super) fn show(
    ui: &mut Ui,
    editor: egui::TextEdit<'_>,
    gutter: Option<Rect>,
    requested: Option<u64>,
    complete: bool,
) -> (TextEditOutput, Rect) {
    let id = ui.make_persistent_id("project-file-revealed-row");
    let pass = ui.ctx().cumulative_pass_nr();
    let old = ui
        .data(|d| d.get_temp::<(egui::Id, u64, u64)>(id))
        .filter(|(_, last, _)| last.checked_add(1) == Some(pass));
    let pending = requested.or_else(|| old.map(|(_, _, line)| line));
    let clip = ui.clip_rect();
    let paint = ui.painter().clone();
    let layers = pending.filter(|n| complete && *n != 0).map(|n| {
        (
            n,
            paint.add(egui::Shape::Noop),
            gutter.map(|column| (column, paint.add(egui::Shape::Noop))),
        )
    });
    if let Some(column) = gutter {
        let mut body = clip;
        body.min.x = body.left().max(column.right());
        ui.set_clip_rect(body);
    }
    let edit = editor.show(ui);
    // Only the line, editor ID and previous pass survive. Never retain text,
    // paths or layout. An edit, a new read, find navigation or leaving the
    // pane retires the highlight; an offscreen target can scroll back in.
    if let Some((n, body, column)) = layers
        && !edit.response.changed()
        && (requested.is_some() || old.is_some_and(|(owner, _, _)| owner == edit.response.id))
        && let Some((top, bottom)) = span(&edit.galley, n)
    {
        ui.data_mut(|d| d.insert_temp(id, (edit.response.id, pass, n)));
        let top = (edit.galley_pos.y + top)
            .max(edit.text_clip_rect.top())
            .max(clip.top());
        let bottom = (edit.galley_pos.y + bottom)
            .min(edit.text_clip_rect.bottom())
            .min(clip.bottom());
        let band = |rect: Rect| {
            Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), bottom)).intersect(rect)
        };
        let row = band(edit.text_clip_rect.intersect(ui.clip_rect()));
        if row.is_positive() {
            paint.set(
                body,
                egui::Shape::rect_filled(row, 0., crate::theme::pale_overlay()),
            );
        }
        if let Some((column, index)) = column {
            let number = band(column.intersect(clip));
            if number.is_positive() {
                paint.set(
                    index,
                    egui::Shape::rect_filled(
                        number,
                        0.,
                        crate::theme::accent().gamma_multiply(if ui.visuals().dark_mode {
                            0.32
                        } else {
                            0.2
                        }),
                    ),
                );
            }
        }
    } else if old.is_some() {
        ui.data_mut(|d| d.remove::<(egui::Id, u64, u64)>(id));
    }
    (edit, clip)
}

fn span(galley: &egui::Galley, target: u64) -> Option<(f32, f32)> {
    let mut number = 1;
    let mut start = None;
    let mut end = 0.;
    for row in &galley.rows {
        if number == target {
            start.get_or_insert(row.pos.y);
            end = row.pos.y + row.size.y;
            if row.ends_with_newline {
                break;
            }
        }
        number += u64::from(row.ends_with_newline);
    }
    start.map(|top| (top, end))
}

#[cfg(test)]
mod reveal_tests;

#[cfg(test)]
mod tests {
    use super::super::Tools;
    use egui::{CentralPanel, Context, Pos2, RawInput, Rect, Shape, vec2};

    fn render(body: &str, preview: bool, no_wrap: bool, width: f32) -> (Vec<usize>, usize) {
        let ctx = Context::default();
        let mut tools = Tools {
            preview,
            no_wrap,
            text: body.into(),
            saved: body.into(),
            ..Default::default()
        };
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 680.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    if no_wrap {
                        let id = ui.make_persistent_id(egui::Id::new("project-file-scroll"));
                        let mut state = egui::scroll_area::State::default();
                        state.offset.x = 96.;
                        state.store(ctx, id);
                    }
                    tools.edit_file(ui, tools.text.split('\n').count());
                });
            },
        );
        assert!(!tools.dirty());
        assert_eq!(tools.text, body);
        assert!(output.platform_output.commands.is_empty());
        let mut rows = 0;
        let mut numbers = Vec::new();
        let mut text_left = f32::INFINITY;
        let mut column_right = 0_f32;
        for item in output.shapes {
            if let Shape::Text(label) = item.shape {
                let text = label.galley.text();
                if text == body {
                    rows = label.galley.rows.len();
                    text_left = item.clip_rect.left();
                    if no_wrap {
                        // The long row really moved behind the fixed gutter.
                        assert!(label.pos.x < text_left);
                    }
                } else if let Ok(number) = text.parse::<usize>() {
                    column_right = column_right.max(item.clip_rect.right());
                    numbers.push(number);
                }
            }
        }
        assert!(column_right <= text_left);
        (numbers, rows)
    }

    #[test]
    fn numbered_file_counts_blank_and_final_rows_but_not_soft_wraps() {
        for preview in [false, true] {
            for (text, expected) in [
                ("", 1),
                ("abc", 1),
                ("abc\n", 2),
                ("abc\r\n", 2),
                ("\n\n", 3),
            ] {
                let (numbers, _) = render(text, preview, false, 360.);
                assert_eq!(numbers, (1..=expected).collect::<Vec<_>>());
            }
            let long = format!("{}\r\n\nend", "abc ".repeat(42));
            let (numbers, rows) = render(&long, preview, false, 360.);
            assert_eq!(numbers, [1, 2, 3]);
            assert!(rows > 3);
            let (numbers, rows) = render(&long, preview, true, 360.);
            assert_eq!(numbers, [1, 2, 3]);
            assert_eq!(rows, 3);
        }
    }

    #[test]
    fn narrow_file_keeps_its_original_text_without_numbers() {
        for preview in [false, true] {
            let (numbers, rows) = render("abc\r\nxyz", preview, false, 245.);
            assert!(numbers.is_empty());
            assert_eq!(rows, 2);
        }
    }
}
