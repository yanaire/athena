//! Page-level search runs off the event loop. Closing the reader or changing
//! the search invalidates the pending scan, including its next page.
use super::pdf_text;
use anyhow::Result;
use egui::{TextEdit, Ui};
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};

fn matches(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}
fn find(bytes: Arc<Vec<u8>>, query: &str, alive: impl Fn() -> bool) -> Result<Vec<u32>> {
    let doc = super::paper::pdf(bytes)?;
    let mut pages = Vec::new();
    let mut cache = hayro::hayro_interpret::InterpreterCache::new();
    for (num, page) in doc.pages().iter().enumerate() {
        if !alive() {
            return Ok(Vec::new());
        }
        if num != 0 && num.is_multiple_of(50) {
            cache = Default::default();
        }
        if matches(&pdf_text::with_cache(page, &cache), query) {
            pages.push(num as u32 + 1);
        }
    }
    Ok(pages)
}

type PendingScan = (Arc<()>, Receiver<Result<Vec<u32>>>);

#[derive(Default)]
pub(super) struct Search {
    pub open: bool,
    query: String,
    results: Option<Vec<u32>>,
    running: Option<PendingScan>,
    error: bool,
}
impl Search {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        bytes: &Arc<Vec<u8>>,
        text: Option<&[String]>,
        page: u32,
    ) -> Option<u32> {
        if !self.open {
            self.running = None;
            return None;
        }
        let mut target = None;
        if let Some((guard, rx)) = self.running.take() {
            match rx.try_recv() {
                Ok(Ok(found)) => {
                    target = found
                        .iter()
                        .find(|p| **p >= page)
                        .or_else(|| found.first())
                        .copied();
                    self.results = Some(found);
                }
                Err(mpsc::TryRecvError::Empty) => self.running = Some((guard, rx)),
                _ => self.error = true,
            }
        }
        ui.horizontal_wrapped(|ui| {
            let edit = ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text("논문에서 찾기")
                    .char_limit(180)
                    .desired_width((ui.available_width() - 70.).clamp(80., 280.)),
            );
            if edit.changed() {
                self.running = None;
                self.error = false;
                self.results = None;
            }
            let query = self.query.trim().to_lowercase();
            let submit = ui
                .add_enabled(
                    !query.is_empty() && self.running.is_none(),
                    egui::Button::new("검색"),
                )
                .clicked()
                || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if submit && !query.is_empty() {
                self.results = None;
                self.error = false;
                if let Some(text) = text {
                    let found = text
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| matches(s, &query))
                        .map(|(i, _)| i as u32 + 1)
                        .collect::<Vec<_>>();
                    target = found
                        .iter()
                        .find(|p| **p >= page)
                        .or_else(|| found.first())
                        .copied();
                    self.results = Some(found);
                } else {
                    let owned = bytes.clone();
                    let token = Arc::new(());
                    let check = Arc::downgrade(&token);
                    let (tx, rx) = mpsc::channel();
                    self.running = Some((token, rx));
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(find(owned, &query, || check.strong_count() > 0));
                        ctx.request_repaint();
                    });
                }
            }
            if self.error {
                ui.label("본문을 검색할 수 없습니다.");
            }
            if self.running.is_some() {
                ui.spinner();
            }
            if let Some(found) = &self.results {
                if found.is_empty() {
                    ui.weak("일치하는 쪽이 없습니다.");
                } else {
                    ui.label(format!("{}개 쪽", found.len()));
                    if ui.button("이전 위치").clicked() {
                        target = found
                            .iter()
                            .rev()
                            .find(|p| **p < page)
                            .or_else(|| found.last())
                            .copied();
                    }
                    if ui.button("다음 위치").clicked() {
                        target = found
                            .iter()
                            .find(|p| **p > page)
                            .or_else(|| found.first())
                            .copied();
                    }
                }
            }
        });
        target
    }
}
#[test]
fn pdf_search_uses_actual_pages_and_checks_for_cancellation() -> Result<()> {
    let data =
        include_bytes!("../../../../docs/native-engine/evidence/synthetic-emg/manuscript.pdf");
    let bytes = Arc::new(data.to_vec());
    assert!(find(bytes.clone(), "measured evidence appendix", || true)?.contains(&2));
    assert!(find(bytes, "measured", || false)?.is_empty());
    Ok(())
}
