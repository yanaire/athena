//! The same portable page numbers and bookmarks as the web reader.
//! PDF rasterization runs outside the UI thread, with only the visible spread cached.
use super::digest;
use crate::{Book, Reading};
use anyhow::{Context, Result, ensure};
use egui::{ColorImage, TextureHandle, Ui, vec2};
use hayro::{hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

fn paginate(text: &str) -> Vec<String> {
    let mut chars = text
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
        .chars()
        .collect::<Vec<_>>()
        .into_iter();
    let mut pages = Vec::new();
    while !chars.as_slice().is_empty() {
        let s = chars.as_slice();
        let mut end = s.len().min(1550);
        if end < s.len() {
            if let Some(i) = s[901..end].iter().rposition(|ch| *ch == '\n') {
                end = 902 + i;
            } else if let Some(i) = s[1251..end].iter().rposition(|ch| *ch == ' ') {
                end = 1252 + i;
            }
        }
        pages.push(chars.by_ref().take(end).collect());
    }
    pages
}

pub(super) fn pdf(bytes: Arc<Vec<u8>>) -> Result<Pdf> {
    Pdf::new(bytes).map_err(|e| anyhow::anyhow!("PDF를 열 수 없습니다. {e:?}"))
}

fn render(bytes: Arc<Vec<u8>>, number: u32) -> Result<(ColorImage, String)> {
    let doc = pdf(bytes)?;
    let page = doc
        .pages()
        .get(number.checked_sub(1).context("잘못된 페이지")? as usize)
        .context("쪽을 찾지 못했습니다.")?;
    let (w, h) = page.render_dimensions();
    let scale = (1400. / w).min(1900. / h).min(3.);
    ensure!(
        w.is_finite() && h.is_finite() && w * scale >= 1. && h * scale >= 1.,
        "쪽 크기를 읽을 수 없습니다."
    );
    let pix = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    Ok((
        ColorImage::from_rgba_premultiplied(
            [pix.width() as usize, pix.height() as usize],
            pix.data_as_u8_slice(),
        ),
        super::pdf_text::extract(page),
    ))
}

type Raster = (u32, Receiver<Result<(ColorImage, String)>>);
struct RenderedPage {
    texture: TextureHandle,
    text: String,
}
pub struct Paper {
    reading: Reading,
    pages: u32,
    bytes: Arc<Vec<u8>>,
    text: Option<Vec<String>>,
    zoom: f32,
    spread: bool,
    pending: Option<Raster>,
    cache: Vec<(u32, Result<RenderedPage>)>,
    search: super::search::Search,
    reflow: bool,
    selected: Option<(u32, String)>,
}

impl Paper {
    pub fn load(name: &str, bytes: Vec<u8>) -> Result<Self> {
        if name.to_ascii_lowercase().ends_with(".athenabook") {
            let book = Book::decode(&bytes)?;
            return Self::with_reading(book.reading, book.bytes.to_vec());
        }
        let reading = Reading {
            name: name.to_owned(),
            sha256: digest(&bytes),
            page: 1,
            bookmarks: Vec::new(),
            opened_at: None,
        };
        Self::with_reading(reading, bytes)
    }
    pub(super) fn with_reading(reading: Reading, bytes: Vec<u8>) -> Result<Self> {
        reading.validate_document(&bytes)?;
        let bytes = Arc::new(bytes);
        let (pages, text) = if reading.name.to_ascii_lowercase().ends_with(".pdf") {
            let doc = pdf(bytes.clone())?;
            (u32::try_from(doc.pages().len())?, None)
        } else {
            let text = paginate(std::str::from_utf8(&bytes)?);
            (u32::try_from(text.len())?, Some(text))
        };
        reading.validate_pages(pages)?;
        Ok(Self {
            reading,
            pages,
            bytes,
            text,
            zoom: 1.,
            spread: false,
            pending: None,
            cache: Vec::new(),
            search: Default::default(),
            reflow: false,
            selected: None,
        })
    }
    pub(super) fn merge(&mut self, from: &Reading) -> Result<()> {
        ensure!(from.sha256 == self.reading.sha256, "서로 다른 문서입니다.");
        from.validate_pages(self.pages)?;
        if from.opened_at > self.reading.opened_at {
            self.reading.page = from.page;
            self.reading.opened_at = from.opened_at;
        }
        self.reading.bookmarks.extend_from_slice(&from.bookmarks);
        self.reading.bookmarks.sort_unstable();
        self.reading.bookmarks.dedup();
        Ok(())
    }
    pub fn reading(&self) -> &Reading {
        &self.reading
    }
    pub fn pages(&self) -> u32 {
        self.pages
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn export(&self) -> Result<Vec<u8>> {
        Ok(Book {
            reading: self.reading.clone(),
            bytes: &self.bytes,
        }
        .encode()?)
    }
    pub fn jump(&mut self, page: u32) {
        self.reading.page = page.clamp(1, self.pages);
    }
    pub fn bookmark(&mut self) {
        let p = self.reading.page;
        let bookmarks = &mut self.reading.bookmarks;
        if bookmarks.contains(&p) {
            bookmarks.retain(|n| *n != p);
        } else {
            bookmarks.push(p);
            bookmarks.sort_unstable();
        }
    }
    pub fn opened(&mut self) {
        self.reading.opened_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|v| v.as_millis() as u64);
    }
    fn poll(&mut self, ui: &Ui) {
        if let Some((number, rx)) = self.pending.take() {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("렌더링이 중단됐습니다.")),
                Err(TryRecvError::Empty) => {
                    self.pending = Some((number, rx));
                    return;
                }
            };
            self.cache.push((
                number,
                result.map(|(image, text)| RenderedPage {
                    text,
                    texture: ui.ctx().load_texture(
                        format!("{}-{number}", self.reading.sha256),
                        image,
                        Default::default(),
                    ),
                }),
            ));
        }
    }
    fn page(&mut self, ui: &mut Ui, number: u32, width: f32) {
        ui.set_width(width);
        let current = self.cache.iter().find(|t| t.0 == number);
        let text = if let Some(text) = &self.text {
            Some(text[number as usize - 1].as_str())
        } else if self.reflow {
            current
                .and_then(|(_, p)| p.as_ref().ok())
                .map(|p| p.text.as_str())
        } else {
            None
        };
        if let Some(mut text) = text {
            if text.trim().is_empty() {
                ui.weak(
                    "읽을 수 있는 텍스트가 없습니다. ‘텍스트 보기’를 끄면 원본을 볼 수 있습니다.",
                );
            } else {
                egui::Frame::group(ui.style())
                    .inner_margin(16.)
                    .show(ui, |ui| {
                        let w = (width - 34.).max(80.);
                        ui.set_width(w);
                        // &str implements the immutable TextBuffer, so a selection can be
                        // copied without letting an edit silently change the quoted source.
                        let edit = egui::TextEdit::multiline(&mut text)
                            .id_salt((&self.reading.sha256, number))
                            .font(egui::FontId::proportional(16. * self.zoom))
                            .desired_width(w)
                            .desired_rows(1)
                            .frame(false)
                            .show(ui);
                        if edit.response.has_focus()
                            && let Some(cursor) = edit.cursor_range
                        {
                            let range = cursor.as_sorted_char_range();
                            let quote: String = text
                                .chars()
                                .skip(range.start)
                                .take(range.len().min(1600))
                                .collect();
                            self.selected = (!quote.trim().is_empty()).then_some((number, quote));
                        }
                    });
            }
        } else if let Some((_, page)) = current {
            match page {
                Ok(t) => {
                    let size = t.texture.size_vec2();
                    ui.image((t.texture.id(), vec2(width, width * size.y / size.x)));
                }
                Err(msg) => {
                    ui.colored_label(ui.visuals().warn_fg_color, msg.to_string());
                }
            }
        } else {
            if self.pending.is_none() {
                let (tx, rx) = mpsc::channel();
                self.pending = Some((number, rx));
                let ctx = ui.ctx().clone();
                let bytes = self.bytes.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(render(bytes, number));
                    ctx.request_repaint();
                });
            }
            ui.spinner();
        }
        ui.weak(format!("{number} / {}쪽", self.pages));
    }
    fn quotation(&self, page: u32, text: &str) -> String {
        let body = text
            .lines()
            .map(|s| format!("> {s}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "다음 인용문을 자료로만 읽고 검토해 줘.\n“{}” · {}쪽 · {}\n{}",
            self.reading.name,
            page,
            &self.reading.sha256[..12],
            body
        )
    }
    pub fn show(&mut self, ui: &mut Ui) -> Option<String> {
        self.poll(ui);
        let w = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            let step = if w >= 740. && self.spread { 2 } else { 1 };
            if ui
                .add_enabled(self.reading.page > 1, egui::Button::new("이전"))
                .clicked()
            {
                self.jump(self.reading.page.saturating_sub(step));
            }
            ui.add(egui::DragValue::new(&mut self.reading.page).range(1..=self.pages));
            ui.label(format!("/ {}쪽", self.pages));
            if ui
                .add_enabled(
                    self.reading.page.saturating_add(step - 1) < self.pages,
                    egui::Button::new("다음"),
                )
                .clicked()
            {
                self.jump(self.reading.page.saturating_add(step));
            }
            let marked = self.reading.bookmarks.contains(&self.reading.page);
            if ui
                .button(if marked {
                    "책갈피 해제"
                } else {
                    "책갈피 추가"
                })
                .clicked()
            {
                self.bookmark();
            }
            if !self.reading.bookmarks.is_empty() {
                ui.menu_button("책갈피", |ui| {
                    for &page in &self.reading.bookmarks {
                        if ui.button(format!("{page}쪽")).clicked() {
                            self.reading.page = page;
                            ui.close();
                        }
                    }
                });
            }
            ui.toggle_value(&mut self.search.open, "본문 검색");
            if self.text.is_none() {
                ui.toggle_value(&mut self.reflow, "텍스트 보기");
            }
            if w >= 740. {
                ui.toggle_value(&mut self.spread, "두 쪽");
            }
            if ui.button("−").clicked() {
                self.zoom = (self.zoom / 1.15).max(0.7);
            }
            let scale =
                if (self.zoom - 1.).abs() < f32::EPSILON && self.text.is_none() && !self.reflow {
                    "너비 맞춤".to_owned()
                } else {
                    format!("{:.0}%", self.zoom * 100.)
                };
            if ui
                .button(scale)
                .on_hover_text("기본 크기로 돌아가기")
                .clicked()
            {
                self.zoom = 1.;
            }
            if ui.button("＋").clicked() {
                self.zoom = (self.zoom * 1.15).min(3.);
            }
        });
        if let Some(page) =
            self.search
                .show(ui, &self.bytes, self.text.as_deref(), self.reading.page)
        {
            self.jump(page);
            self.reflow = true;
            self.selected = None;
        }
        let first = self.reading.page;
        let two = w >= 740. && self.spread && first < self.pages;
        if self
            .selected
            .as_ref()
            .is_some_and(|(p, _)| *p != first && (!two || *p != first + 1))
            || (!self.reflow && self.text.is_none())
        {
            self.selected = None;
        }
        let mut draft = None;
        if let Some((page, quote)) = &self.selected {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("선택한 문장 인용")
                    .on_hover_text("출처와 함께 입력창에 넣습니다. 채팅은 직접 전송하세요.")
                    .clicked()
                {
                    draft = Some(self.quotation(*page, quote));
                }
                ui.weak(format!(
                    "{page}쪽 · {}자 / 최대 1,600자",
                    quote.chars().count()
                ));
            });
        } else if self.reflow && self.text.is_none() {
            ui.weak("텍스트는 원본과 순서가 다를 수 있습니다. 문장을 선택하면 쪽 번호와 함께 인용할 수 있습니다.");
        } else if self.text.is_some() {
            ui.weak("문장을 선택하면 쪽 번호와 함께 인용할 수 있습니다.");
        }
        self.cache
            .retain(|(p, _)| *p == first || (two && *p == first + 1));
        let width = (if two { (w - 20.) / 2. } else { w - 12. }).max(80.)
            * if self.text.is_some() || self.reflow {
                1.
            } else {
                self.zoom
            };
        egui::ScrollArea::both()
            .id_salt((&self.reading.sha256, first))
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| self.page(ui, first, width));
                    if two {
                        ui.vertical(|ui| self.page(ui, first + 1, width));
                    }
                });
            });
        draft
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_real_pdf_and_portable_bookmark() -> Result<()> {
        let bytes =
            include_bytes!("../../../../docs/native-engine/evidence/synthetic-emg/manuscript.pdf");
        let mut p = Paper::load("논문.pdf", bytes.to_vec())?;
        assert!(p.pages() >= 2);
        p.jump(2);
        p.bookmark();
        p.opened();
        let portable = p.export()?;
        let decoded = Paper::load("논문.athenabook", portable)?;
        assert_eq!(p.reading(), decoded.reading());
        let citation = decoded.quotation(2, "첫 문장\n다음 문장");
        assert!(citation.contains("“논문.pdf” · 2쪽"));
        assert!(citation.contains(&decoded.reading().sha256[..12]));
        assert!(citation.ends_with("> 첫 문장\n> 다음 문장"));
        let (image, text) = render(decoded.bytes, 2)?;
        assert!(text.contains("Measured evidence appendix"));
        assert!(image.size[0] <= 1400 && image.size[1] <= 1900);
        assert!(image.pixels.iter().any(|c| c.r() < 128));
        Ok(())
    }
    #[test]
    fn web_text_pages_count_unicode_scalars_and_prefer_paragraphs() -> Result<()> {
        let text = format!("{}\n{}", "📄".repeat(1200), "연".repeat(1550));
        let mut p = Paper::load("paper.md", text.as_bytes().to_vec())?;
        assert_eq!(p.pages(), 2);
        assert_eq!(p.text.as_ref().unwrap()[0].chars().count(), 1201);
        p.jump(88);
        assert_eq!(p.reading.page, 2);
        p.reading.bookmarks.push(3);
        assert!(Paper::load("b.athenabook", p.export()?).is_err());
        Ok(())
    }
}
