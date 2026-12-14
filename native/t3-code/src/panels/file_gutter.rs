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
