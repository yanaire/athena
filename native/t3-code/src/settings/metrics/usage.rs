//! Usage display for existing local profile records only.
use super::*;
use crate::locale::{message, tr};
use chrono::Utc;
mod shortcuts;
mod summary;
use summary::{Metric, Period, Summary, Window};

#[derive(PartialEq)]
struct Owner {
    generation: u64,
    access: u64,
    environment: String,
}

struct Read {
    serial: u64,
    owner: Owner,
    window: Window,
    snapshot: Option<Value>,
    // Reparse only for a new response or changed search, not every frame.
    visible: std::cell::OnceCell<Option<Summary>>,
}

impl Read {
    fn summary(&self, filter: &str) -> Option<&Summary> {
        let data = self.snapshot.as_ref()?;
        self.visible
            .get_or_init(|| Summary::read(&self.window, data, filter))
            .as_ref()
    }

    fn accept(&mut self, serial: u64, owner: &Owner, data: Value) {
        if self.serial == serial
            && owner == &self.owner
            && self.snapshot.is_none()
            && self.window.matches(&data)
        {
            self.snapshot = Some(data);
        }
    }
}

#[derive(Default)]
pub(super) struct Usage {
    period: Period,
    metric: Metric,
    filter: String,
    read: Option<Read>,
    visit: Option<(u64, shortcuts::Visit)>,
}

impl App {
    fn usage_owner(&self) -> Owner {
        Owner {
            generation: self.generation,
            access: self.jobs.provider_clock().1,
            environment: s(&self.config["environment"], "environmentId").into(),
        }
    }

    pub(crate) fn receive_usage(&mut self, serial: u64, data: Value) {
        let owner = self.usage_owner();
        if let Some(read) = &mut self.settings.metrics.usage.read {
            read.accept(serial, &owner, data);
        }
    }

    pub(crate) fn load_usage(&mut self) {
        let window = Window::new(self.settings.metrics.usage.period, Utc::now());
        let owner = self.usage_owner();
        self.load(Job::Usage, "server.getUsageSummary", window.input());
        self.settings.metrics.usage.read = Some(Read {
            serial: self.jobs.last_issued(),
            owner,
            window,
            snapshot: None,
            visible: Default::default(),
        });
    }

    pub(crate) fn usage_screen(&mut self, ui: &mut Ui) {
        if self.account_screen(ui) {
            return;
        }
        heading(ui, tr("Usage", "사용량"));
        let owner = self.usage_owner();
        let m = &mut self.settings.metrics.usage;
        if m.controls(ui) {
            self.load_usage();
            return;
        }
        if self.jobs.busy(Job::Usage) {
            ui.spinner();
            return;
        }
        let response = m
            .read
            .as_ref()
            .filter(|r| r.owner == owner && !owner.environment.is_empty())
            .and_then(|r| r.summary(&m.filter).map(|s| (&r.window, s)));
        let Some((window, summary)) = response else {
            caption(
                ui,
                tr(
                    "Refresh to load usage for this profile.",
                    "새로고침하여 이 프로필의 사용량을 불러오세요.",
                ),
            );
            return;
        };
        caption(ui, &window.label());
        if summary.models.is_empty() {
            let label = if m.filter.trim().is_empty() {
                tr(
                    "No usage reported for this period.",
                    "이 기간에 제공자가 보고한 사용량이 없습니다.",
                )
            } else {
                tr("No matching models.", "일치하는 모델이 없습니다.")
            };
            caption(ui, label);
            return;
        }
        summary.render(ui, m.metric);
    }
}

impl Usage {
    fn controls(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.metric, Metric::Cost, tr("Cost", "비용"));
            ui.selectable_value(&mut self.metric, Metric::Tokens, tr("Tokens", "토큰"));
            ui.separator();
            let old = self.period;
            for period in [
                Period::PastDay,
                Period::Week,
                Period::Month,
                Period::Quarter,
            ] {
                ui.selectable_value(&mut self.period, period, period.label());
            }
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(155.)
                        .hint_text(tr("Search models", "모델 검색")),
                )
                .changed()
                && let Some(read) = &mut self.read
            {
                read.visible.take();
            }
            let refresh = button(ui, Icon::Refresh, "", false)
                .on_hover_text(tr("Refresh", "새로고침"))
                .clicked();
            refresh || old != self.period
        })
        .inner
    }
}

impl Summary {
    fn render(&self, ui: &mut Ui, metric: Metric) {
        ui.horizontal_wrapped(|ui| {
            chip(ui, &self.total.label(Metric::Tokens), accent());
            chip(
                ui,
                &self.total.label(Metric::Cost),
                if self.total.unpriced == 0 {
                    success()
                } else {
                    muted()
                },
            );
        });
        if self.total.unpriced > 0 {
            let count = self.total.unpriced;
            caption(
                ui,
                &message!(
                    "Unpriced records excluded from cost: {count}",
                    "비용 미확인 {count}건 제외"
                ),
            );
        }
        if metric == Metric::Cost {
            caption(
                ui,
                tr(
                    "Reported and estimated costs in USD, not a bill.",
                    "제공자가 보고하거나 단가로 추정한 미국 달러 금액이며 청구서가 아닙니다.",
                ),
            );
        }
        self.chart(ui, metric);
        egui::ScrollArea::horizontal()
            .id_salt("usage-results")
            .show(ui, |ui| {
                egui::Grid::new("usage")
                    .min_col_width(72.)
                    .striped(true)
                    .show(ui, |ui| {
                        for header in [
                            tr("Model", "모델"),
                            tr("Input", "입력"),
                            tr("Output", "출력"),
                            tr("Cost", "비용"),
                        ] {
                            ui.strong(header);
                        }
                        ui.end_row();
                        for ((provider, model), amount) in &self.models {
                            ui.label(format!("{provider}  /  {model}"));
                            ui.label(amount.input.to_string());
                            ui.label(amount.output.to_string());
                            ui.label(amount.label(Metric::Cost));
                            ui.end_row();
                        }
                    });
            });
    }
    fn chart(&self, ui: &mut Ui, metric: Metric) {
        let count = self.series.len();
        let width = ui.available_width();
        if count == 0 || width < 32. {
            return;
        }
        let max = self
            .series
            .iter()
            .filter_map(|(_, a)| a.number(metric))
            .fold(0.0_f64, f64::max);
        let (outer, r) = ui.allocate_exact_size(vec2(width, 114.), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(outer, 6, side());
        let rect = outer.shrink(8.);
        let step = rect.width() / count as f32;
        let hovered = r
            .hover_pos()
            .filter(|pos| rect.contains(*pos))
            .map(|pos| ((pos.x - rect.left()) / step).floor() as usize);
        for (i, (_, amount)) in self.series.iter().enumerate() {
            let x = rect.left() + step * i as f32;
            let w = step.min((step - 2.).max(1.));
            if hovered == Some(i) {
                p.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, rect.height())),
                    2,
                    muted().gamma_multiply(0.15),
                );
            }
            let (h, color) = match amount.number(metric) {
                Some(value) if value > 0. => {
                    (((value / max) as f32 * rect.height()).max(1.), accent())
                }
                None => (3., muted()),
                _ => continue,
            };
            p.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, rect.bottom() - h), vec2(w, h)),
                2,
                color,
            );
        }
        if let Some((label, amount)) = hovered.and_then(|i| self.series.get(i)) {
            r.on_hover_text(format!("{label} UTC\n{}", amount.label(metric)));
        }
    }
}

#[cfg(test)]
mod tests;
