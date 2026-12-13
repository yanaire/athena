//! Read-only, opt-in Athena example. Never starts a research engine.
use super::App;
use crate::{
    locale::{message, tr},
    theme::{accent, border, heading::font, ink, muted},
};
use egui::{Id, RichText, ScrollArea, Ui};
use index::{Kind, Receipt, Sample};

mod index;
mod quote;
mod sample;
mod scope;
mod tabs;
mod views;
use scope::{Snapshot, Visit};

pub(super) fn title() -> &'static str {
    tr("Athena · Preview", "아테나 · 미리보기")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Conversation,
    Library,
    Cad,
    Results,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Conversation => tr("This conversation", "이 대화"),
            Self::Library => tr("Bookshelf", "서재"),
            Self::Cad => "CAD",
            Self::Results => tr("Results", "결과"),
        }
    }
}

#[derive(Default)]
pub(super) struct Preview {
    scope: Option<Id>,
    tab: Tab,
    opened: Option<Kind>,
    pending: Option<quote::Edit>,
}

impl App {
    #[cfg(feature = "athena-preview")]
    pub(crate) fn sample_button_scope(&self) -> Option<Id> {
        if self.tools.dirty() || self.settings.visible {
            return None;
        }
        self.sample_visit().map(Visit::id)
    }

    pub(super) fn athena_preview(&mut self, ui: &mut Ui) {
        let visit = self.sample_visit();
        self.tools.athena_preview.visit(visit.map(Visit::id));
        let Some(visit) = visit else {
            ui.label(tr(
                "Choose an active thread to view the sample.",
                "예시를 보려면 활성 대화를 선택하세요.",
            ));
            return;
        };
        let Some(data) = index::sample() else {
            ui.label(tr(
                "Could not read the built-in example.",
                "내장 예시를 읽을 수 없습니다.",
            ));
            return;
        };
        let mut snapshot = visit.begin(ui.ctx(), data);
        let mut quote = None;
        let anchor = (self.tools.athena_preview.opened == Some(Kind::Report)
            && self.quote_ready(ui.ctx()))
        .then(|| self.sample_anchor(visit));
        ui.push_id(visit.id(), |ui| {
            self.tools
                .athena_preview
                .render(ui, data, &mut snapshot, anchor, &mut quote)
        });
        if snapshot.commit(ui.ctx(), data, self.sample_visit())
            && let Some(text) = quote
            && self.quote_ready(ui.ctx())
        {
            self.tools.athena_preview.pending =
                Some(quote::Edit::new(visit, &self.draft, text, ui.ctx()));
        }
    }
}

impl Preview {
    fn visit(&mut self, scope: Option<Id>) {
        if self.scope != scope {
            *self = Self {
                scope,
                ..Self::default()
            };
        }
    }

    // Keep the list that opened an item as the Back destination while
    // highlighting the item's own category in the strip.
    fn active_tab(&self) -> Tab {
        self.opened.map(Tab::for_kind).unwrap_or(self.tab)
    }

    fn render(
        &mut self,
        ui: &mut Ui,
        data: &Sample<'_>,
        snapshot: &mut Snapshot,
        anchor: Option<Id>,
        quote: &mut Option<String>,
    ) {
        if let Some(tab) = tabs::strip(ui, self.active_tab()) {
            self.tab = tab;
            self.opened = None;
        }
        let (rule, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.), egui::Sense::hover());
        ui.painter().hline(
            (rule.left() - 8.)..=(rule.right() + 8.),
            rule.center().y,
            egui::Stroke::new(1_f32, border().gamma_multiply(0.6)),
        );
        ui.add_space(1.);
        ui.label(
            RichText::new(tr(
                "Sample only · Research engine disconnected",
                "예시 전용 · 연구 엔진 연결 안 됨",
            ))
            .font(font(ui.painter(), 12., false))
            .color(muted()),
        );
        ui.add_space(8.);
        // Switching tabs never loads the sample into another conversation.
        let viewer = self.opened.or_else(|| {
            self.tab
                .viewer()
                .filter(|&kind| snapshot.loaded || snapshot.book(kind).saved)
        });
        if let Some(kind) = viewer
            && !ui
                .push_id(("sample-header", self.tab, kind as usize), |ui| {
                    self.header(ui, &data.receipts[kind as usize], kind, snapshot)
                })
                .inner
        {
            return;
        }
        let scroll_id = (self.tab, self.opened.map(|k| k as usize));
        ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(kind) = viewer {
                    self.reader(ui, data, kind, snapshot, anchor, quote);
                } else if let Some(kind) = self.tab.viewer() {
                    ui.label(match kind {
                        Kind::Model => tr("No sample model yet.", "아직 예시 모델이 없습니다."),
                        _ => tr("No sample data yet.", "아직 예시 데이터가 없습니다."),
                    });
                    self.conversation_link(ui);
                } else {
                    self.list(ui, data, snapshot);
                }
            });
    }

    fn conversation_link(&mut self, ui: &mut Ui) {
        if ui
            .button(tr("View conversation outputs", "대화 결과 보기"))
            .clicked()
        {
            self.tab = Tab::Conversation;
        }
    }

    fn list(&mut self, ui: &mut Ui, data: &Sample<'_>, snapshot: &mut Snapshot) {
        if self.tab == Tab::Conversation {
            if !snapshot.loaded {
                ui.add_space((ui.available_height() * 0.5 - 70.).max(0.));
                ui.vertical_centered(|ui| {
                    ui.set_max_width(ui.available_width().min(256.));
                    ui.spacing_mut().item_spacing.y = 12.;
                    let (bounds, _) =
                        ui.allocate_exact_size(egui::vec2(28., 28.), egui::Sense::hover());
                    tabs::documents(ui, bounds.center(), bounds.width(), muted());
                    ui.label(
                        RichText::new(tr("No outputs yet", "아직 결과가 없습니다"))
                            .font(font(ui.painter(), 14., true))
                            .line_height(Some(20.))
                            .color(ink()),
                    );
                    ui.label(
                        RichText::new(tr(
                            "Load the built-in example to explore its files.",
                            "내장 예시를 불러오면 파일을 볼 수 있습니다.",
                        ))
                        .font(font(ui.painter(), 12., false))
                        .line_height(Some(19.5))
                        .color(muted()),
                    );
                    if ui
                        .button(tr("Load sample results", "예시 결과 불러오기"))
                        .clicked()
                    {
                        snapshot.loaded = true;
                    }
                });
                return;
            }
            ui.label(
                RichText::new(tr("RC filter response", "RC 필터 응답"))
                    .size(19.)
                    .strong()
                    .color(ink()),
            );
            ui.label(
                RichText::new(tr(
                    "Ideal low-pass · 1 kHz cutoff",
                    "이상적 저역 통과 필터 · 차단 주파수 1 kHz",
                ))
                .size(13.)
                .color(muted()),
            );
            ui.add_space(12.);
            if views::curve(ui, &data.points, true).clicked() {
                self.opened = Some(Kind::Data);
            }
            ui.add_space(14.);
            ui.label(RichText::new(tr("Conversation results", "대화 결과")).strong());
        } else {
            ui.label(
                RichText::new(tr("Saved papers", "보관한 문서"))
                    .size(18.)
                    .strong(),
            );
            ui.label(
                RichText::new(tr(
                    "Shared across this project until the app closes.",
                    "앱을 닫기 전까지 이 프로젝트의 대화에서 공유됩니다.",
                ))
                .size(12.)
                .color(muted()),
            );
            if !snapshot.book(Kind::Report).saved {
                ui.add_space(18.);
                ui.label(tr(
                    "Open the draft and choose “Add to library”.",
                    "초안을 열고 ‘보관함에 추가’를 선택하세요.",
                ));
                self.conversation_link(ui);
                return;
            }
        }
        ui.add_space(4.);
        for kind in Kind::ALL {
            let receipt = &data.receipts[kind as usize];
            if self.tab == Tab::Library && kind != Kind::Report {
                continue;
            }
            ui.separator();
            ui.add_space(3.);
            if ui
                .add(
                    egui::Button::selectable(
                        false,
                        RichText::new(receipt.name).size(14.).color(ink()),
                    )
                    .wrap(),
                )
                .clicked()
            {
                self.opened = Some(kind);
            }
            let detail = match kind {
                Kind::Report => tr("Markdown · Draft", "Markdown · 초안"),
                Kind::Data => tr("CSV · 9 frequencies", "CSV · 주파수 9개"),
                Kind::Model => tr("STEP · Sample plate", "STEP · 예제 평판"),
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(" {detail}   ·   {}", size(receipt)))
                        .size(12.)
                        .color(muted()),
                );
                if snapshot.book(kind).saved {
                    ui.label(
                        RichText::new(tr("Saved", "보관됨"))
                            .size(12.)
                            .color(accent()),
                    );
                }
            });
            ui.add_space(6.);
        }
    }

    // Keep navigation and save controls visible above a long article or table.
    fn header(
        &mut self,
        ui: &mut Ui,
        receipt: &Receipt<'_>,
        kind: Kind,
        snapshot: &mut Snapshot,
    ) -> bool {
        if self.opened.is_some() {
            if ui
                .button(message!("‹ {}", "‹ {}", self.tab.label()))
                .clicked()
            {
                self.opened = None;
                return false;
            }
            ui.add_space(10.);
        }
        ui.label(RichText::new(receipt.name).size(17.).strong().color(ink()));
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("v{} · {}", receipt.version, size(receipt)))
                    .color(muted())
                    .size(12.),
            );
            let saved = &mut snapshot.book(kind).saved;
            if ui
                .button(if *saved {
                    tr("Remove from library", "보관함에서 빼기")
                } else {
                    tr("Add to library", "보관함에 추가")
                })
                .clicked()
            {
                *saved = !*saved;
            }
        });
        ui.add_space(12.);
        if !snapshot.book(kind).saved && (self.tab == Tab::Library || !snapshot.loaded) {
            self.opened = None;
            return false;
        }
        true
    }

    fn reader(
        &mut self,
        ui: &mut Ui,
        data: &Sample<'_>,
        kind: Kind,
        snapshot: &mut Snapshot,
        anchor: Option<Id>,
        quote: &mut Option<String>,
    ) {
        let slot = kind as usize;
        let receipt = &data.receipts[slot];
        match kind {
            Kind::Report => {
                *quote =
                    views::article(ui, sample::REPORT, &mut snapshot.book(kind).section, anchor)
            }
            Kind::Data => views::data(ui, &data.points),
            Kind::Model => views::plate(ui, data.size_mm),
        }
        ui.add_space(12.);
        ui.separator();
        egui::CollapsingHeader::new(tr("Sample details", "예시 정보"))
            .id_salt(("sample-details", self.tab, slot))
            .show(ui, |ui| {
                ui.label(format!("{} · {} B", receipt.name, receipt.size));
                ui.label("SHA-256");
                ui.label(
                    RichText::new(receipt.sha256)
                        .monospace()
                        .size(11.)
                        .color(muted()),
                );
            });
    }
}

fn size(receipt: &Receipt<'_>) -> String {
    if receipt.size < 1024 {
        format!("{} B", receipt.size)
    } else {
        format!("{:.1} KiB", receipt.size as f32 / 1024.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_threads_or_revisiting_discards_preview_selection() {
        let mut panel = Preview::default();
        for scope in [
            Some(Id::new(("A", 1))),
            Some(Id::new(("B", 2))),
            Some(Id::new(("A", 3))),
            None,
        ] {
            panel.visit(scope);
            assert!(panel.opened.is_none() && panel.tab == Tab::Conversation);

            panel.opened = Some(Kind::Model);
            panel.tab = Tab::Library;

            panel.visit(scope);
            assert_eq!(panel.opened, Some(Kind::Model));
        }
    }
}
