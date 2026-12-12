//! Covers use the document's fingerprint. Browsing does not read or rasterize
//! every PDF, even after importing a large project from the web reader.
use crate::Reading;
use egui::{Align2, Button, Color32, FontId, Label, Rect, RichText, Ui, vec2};

pub enum BookAction {
    Open(String),
    Remove(String),
}

#[derive(Default)]
pub struct Bookcase {
    query: String,
    remove: Option<String>,
}

fn title(name: &str) -> (String, String) {
    let (title, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let mut chars = title.chars();
    let mut visible = chars.by_ref().take(25).collect::<String>();
    if chars.next().is_some() {
        visible.push('…');
    }
    (visible, extension.to_uppercase())
}

fn cover(ui: &mut Ui, book: &Reading) -> bool {
    let palette = [
        (35, 76, 84),
        (101, 63, 65),
        (73, 64, 108),
        (45, 73, 113),
        (57, 84, 62),
        (115, 74, 38),
    ];
    let idx = book
        .sha256
        .as_bytes()
        .iter()
        .take(4)
        .map(|v| *v as usize)
        .sum::<usize>();
    let (r, g, b) = palette[idx % palette.len()];
    let (title, ext) = title(&book.name);
    let w = ui.available_width().clamp(98., 200.);
    let response = ui
        .add_sized(
            [w, 158.],
            Button::new(RichText::new(title).size(15.).color(Color32::WHITE))
                .fill(Color32::from_rgb(r, g, b))
                .corner_radius(4.)
                .wrap(),
        )
        .on_hover_text(&book.name);
    let rect = response.rect;
    let painter = ui.painter();
    painter.rect_filled(
        Rect::from_min_max(
            rect.left_top() + vec2(6., 1.),
            rect.left_bottom() + vec2(8., -1.),
        ),
        0.,
        Color32::from_white_alpha(42),
    );
    painter.text(
        rect.left_top() + vec2(15., 11.),
        Align2::LEFT_TOP,
        ext,
        FontId::monospace(11.),
        Color32::from_gray(226),
    );
    painter.line_segment(
        [
            rect.left_bottom() + vec2(11., -6.),
            rect.right_bottom() + vec2(-3., -6.),
        ],
        (2., Color32::from_white_alpha(126)),
    );
    if !book.bookmarks.is_empty() {
        painter.rect_filled(
            Rect::from_min_size(rect.right_top() + vec2(-23., 0.), vec2(10., 22.)),
            1.,
            Color32::from_rgb(243, 194, 116),
        );
    }
    response.clicked()
}

impl Bookcase {
    pub fn cancel_remove(&mut self) {
        self.remove = None;
    }

    pub fn show(&mut self, ui: &mut Ui, books: &[Reading]) -> Option<BookAction> {
        if books.is_empty() {
            ui.label("논문이나 .athenabook, .athenashelf 파일을 추가하세요.");
            return None;
        }
        if ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .char_limit(180)
                    .hint_text("서재에서 제목 찾기")
                    .desired_width(ui.available_width()),
            )
            .changed()
        {
            self.cancel_remove();
        }
        let query = self.query.trim().to_lowercase();
        let visible = books
            .iter()
            .filter(|book| query.is_empty() || book.name.to_lowercase().contains(&query))
            .collect::<Vec<_>>();
        let mut action = None;
        if let Some(book) = visible
            .iter()
            .find(|b| self.remove.as_ref() == Some(&b.sha256))
        {
            ui.group(|ui| {
                ui.label(format!(
                    "‘{}’의 개인 사본과 독서 기록을 삭제할까요?",
                    book.name
                ));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("취소").clicked() {
                        self.cancel_remove();
                    }
                    if ui.button("이 기기 사본 삭제").clicked() {
                        action = Some(BookAction::Remove(book.sha256.clone()));
                        self.cancel_remove();
                    }
                });
            });
        } else if visible.is_empty() {
            ui.label("제목이 일치하는 책이 없습니다.");
        } else {
            ui.weak(format!("{}권 · 최근 읽은 순서", visible.len()));
        }
        ui.add_space(6.);
        let count = (ui.available_width() / 148.).floor().clamp(1., 6.) as usize;
        egui::ScrollArea::vertical()
            .id_salt(("athena-books", query, count))
            .show_rows(ui, 222., visible.len().div_ceil(count), |ui, range| {
                for i in range {
                    ui.push_id(i, |ui| {
                        ui.set_min_height(222.);
                        ui.columns(count, |columns| {
                            for (col, book) in columns.iter_mut().zip(&visible[i * count..]) {
                                col.push_id(&book.sha256, |ui| {
                                    ui.vertical_centered(|ui| {
                                        if cover(ui, book) {
                                            action = Some(BookAction::Open(book.sha256.clone()));
                                            self.cancel_remove();
                                        }
                                        let read = if book.opened_at.is_some() {
                                            format!("{}쪽까지 읽음", book.page)
                                        } else {
                                            "읽기 전".into()
                                        };
                                        let label = if book.bookmarks.is_empty() {
                                            read
                                        } else {
                                            format!("{read} · 책갈피 {}", book.bookmarks.len())
                                        };
                                        ui.add(Label::new(RichText::new(label).small()).truncate());
                                        if ui.small_button("서재에서 빼기").clicked() {
                                            self.remove = Some(book.sha256.clone());
                                        }
                                    });
                                });
                            }
                        });
                    });
                }
            });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shelf_reflows_on_small_and_large_panels_and_filters_titles() {
        let books = (0..32)
            .map(|i| Reading {
                name: format!("신호와 시스템의 주파수 응답에 관한 긴 논문 제목 {i:02}.pdf"),
                sha256: format!("{i:064x}"),
                page: 3,
                bookmarks: vec![3],
                opened_at: Some(300),
            })
            .collect::<Vec<_>>();
        let mut shelf = Bookcase::default();
        let ctx = egui::Context::default();
        for w in [275., 800.] {
            for query in ["", "31.PDF", "없는 제목"] {
                shelf.query = query.into();
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 640.))),
                    ..Default::default()
                };
                let output = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        assert!(shelf.show(ui, &books).is_none());
                        assert!(ui.min_rect().width() <= w);
                    });
                });
                assert!(!output.shapes.is_empty());
                let labels = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert!(
                    labels.iter().any(|s| s.contains(match query {
                        "" => "32권",
                        "31.PDF" => "1권",
                        _ => "일치하는 책이 없습니다",
                    })),
                    "{labels:?}"
                );
            }
        }
    }
}
