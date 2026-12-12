//! A single metric per Y axis. Preserve gaps and the original row order.
use anyhow::{Context, Result, ensure};
use egui::{Align2, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use serde_json::Value;

#[derive(Debug)]
pub struct Chart {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    series: Vec<Vec<Option<f64>>>,
    numeric: Vec<usize>,
    x: Option<usize>,
    y: Option<usize>,
    log_x: bool,
    table: bool,
    first: usize,
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}
fn missing(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "" | "na" | "n/a" | "null" | "nan"
    )
}

impl Chart {
    pub fn load(name: &str, data: &[u8]) -> Result<Self> {
        ensure!(data.len() <= 8 * 1024 * 1024, "표가 8 MiB를 넘습니다.");
        if name.ends_with(".json") {
            let value: Value = serde_json::from_slice(data)?;
            let (keys, records) = if let Some(samples) = value["transient_samples"].as_array() {
                (vec!["time_s", "v_out_v"], samples)
            } else if let Some(stats) = value["result"]["statistics"].as_array() {
                (
                    vec![
                        "column",
                        "mean",
                        "min",
                        "max",
                        "count",
                        "missing",
                        "nonNumeric",
                    ],
                    stats,
                )
            } else if let Some(signal) = value["signal"]["rows"].as_array() {
                (
                    vec!["channel", "rms", "early_rms", "late_rms", "unit"],
                    signal,
                )
            } else {
                let row = value.as_object().context("숫자 표를 찾지 못했습니다.")?;
                let (labels, values): (Vec<_>, Vec<_>) = row
                    .iter()
                    .filter(|(_, v)| v.is_number())
                    .map(|(k, v)| (k.clone(), v.to_string()))
                    .unzip();
                let mut result = Self::parse(labels, vec![values])?;
                result.x = None;
                result.y = result.numeric.first().copied();
                result.table = true;
                return Ok(result);
            };
            let rows = records
                .iter()
                .map(|item| {
                    keys.iter()
                        .map(|key| match &item[*key] {
                            Value::Null => String::new(),
                            Value::String(s) => s.clone(),
                            v => v.to_string(),
                        })
                        .collect()
                })
                .collect();
            return Self::parse(keys.into_iter().map(String::from).collect(), rows);
        }
        let delimiter = if name.ends_with(".tsv") { b'\t' } else { b',' };
        let mut input = csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .flexible(true)
            .from_reader(data);
        let headers: Vec<_> = input
            .headers()?
            .iter()
            .map(|s| s.trim().to_owned())
            .collect();
        ensure!(
            !headers.is_empty() && headers.len() <= 64,
            "열은 1~64개만 지원합니다."
        );
        let mut rows = Vec::new();
        for row in input.records() {
            let row = row?;
            ensure!(
                row.len() <= headers.len() && rows.len() < 20_000,
                "최대 2만 행이며 헤더보다 긴 행은 지원하지 않습니다."
            );
            rows.push(
                (0..headers.len())
                    .map(|i| row.get(i).unwrap_or_default().to_owned())
                    .collect(),
            );
        }
        Self::parse(headers, rows)
    }
    fn parse(columns: Vec<String>, rows: Vec<Vec<String>>) -> Result<Self> {
        ensure!(
            !rows.is_empty() && rows.len() <= 20_000 && !columns.is_empty() && columns.len() <= 64,
            "표 크기를 확인하세요."
        );
        let series: Vec<Vec<_>> = (0..columns.len())
            .map(|i| rows.iter().map(|r| number(&r[i])).collect())
            .collect();
        let numeric: Vec<_> = (0..columns.len())
            .filter(|&i| series[i].iter().any(Option::is_some))
            .collect();
        let x =
            (columns.len() > 1 && (numeric.len() > 1 || numeric.first() != Some(&0))).then_some(0);
        let y = numeric.iter().copied().find(|&i| Some(i) != x);
        let mut chart = Self {
            columns,
            rows,
            series,
            numeric,
            x,
            y,
            log_x: false,
            table: y.is_none(),
            first: 0,
        };
        chart.log_x = chart.can_log() && chart.columns[0] == "frequency_hz";
        Ok(chart)
    }
    fn numeric_x(&self) -> Option<usize> {
        self.x.filter(|i| {
            self.numeric.contains(i)
                && self
                    .rows
                    .iter()
                    .all(|r| missing(&r[*i]) || number(&r[*i]).is_some())
        })
    }
    fn can_log(&self) -> bool {
        self.numeric_x()
            .is_some_and(|i| self.series[i].iter().flatten().all(|v| *v > 0.))
    }
    fn points(&self, y: usize) -> Vec<Option<[f64; 2]>> {
        let numeric = self.numeric_x();
        self.series[y]
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let y = (*v)?;
                let x = match numeric {
                    Some(n) => self.series[n][i]?,
                    None => i as f64 + 1.,
                };
                Some([if self.log_x { x.log10() } else { x }, y])
            })
            .collect()
    }
    fn axis(&self) -> &str {
        self.x.map_or("행 번호", |x| &self.columns[x])
    }
    pub fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.y.is_some() {
                ui.selectable_value(&mut self.table, false, "그래프");
                ui.selectable_value(&mut self.table, true, "표");
            }
            ui.weak(format!("{}행 · {}열", self.rows.len(), self.columns.len()));
        });
        if self.table {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.first > 0, egui::Button::new("이전"))
                    .clicked()
                {
                    self.first = self.first.saturating_sub(100);
                }
                ui.label(format!(
                    "{}–{}",
                    self.first + 1,
                    (self.first + 100).min(self.rows.len())
                ));
                if ui
                    .add_enabled(
                        self.first + 100 < self.rows.len(),
                        egui::Button::new("다음"),
                    )
                    .clicked()
                {
                    self.first += 100;
                }
            });
            egui::ScrollArea::both().max_height(520.).show(ui, |ui| {
                egui::Grid::new("source-table")
                    .striped(true)
                    .show(ui, |ui| {
                        for head in &self.columns {
                            ui.strong(head);
                        }
                        ui.end_row();
                        for row in self.rows.iter().skip(self.first).take(100) {
                            for s in row {
                                if missing(s) {
                                    ui.weak(if s.is_empty() { "—" } else { s.as_str() });
                                } else {
                                    ui.label(s);
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
            return;
        }
        let old = self.x;
        ui.horizontal_wrapped(|ui| {
            ui.label("가로축");
            egui::ComboBox::from_id_salt("axis-x")
                .selected_text(self.axis())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.x, None, "행 번호");
                    for (i, name) in self.columns.iter().enumerate() {
                        if self.numeric.len() != 1 || self.y != Some(i) {
                            ui.selectable_value(&mut self.x, Some(i), name);
                        }
                    }
                });
            if old != self.x {
                self.log_x = self.can_log() && self.axis() == "frequency_hz";
                if self.x == self.y {
                    self.y = self.numeric.iter().copied().find(|i| Some(*i) != self.x);
                }
            }
            if self.can_log() {
                ui.checkbox(&mut self.log_x, "로그 축");
            }
            for &n in &self.numeric {
                if Some(n) != self.x {
                    ui.selectable_value(&mut self.y, Some(n), &self.columns[n]);
                }
            }
        });
        let Some(y) = self.y else {
            return;
        };
        let valid = self.series[y].iter().flatten().count();
        let gaps = self.rows.iter().filter(|r| missing(&r[y])).count();
        ui.weak(format!(
            "유효 {valid} · 결측 {gaps} · 숫자 아님 {}",
            self.rows.len() - valid - gaps
        ));
        let points = self.points(y);
        if !points.iter().any(Option::is_some) {
            ui.label("함께 표시할 수 있는 값이 없습니다.");
            return;
        }
        let bounds = |k| {
            points
                .iter()
                .flatten()
                .map(|p| p[k])
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                    (a.min(v), b.max(v))
                })
        };
        let (x0, x1) = bounds(0);
        let (y0, y1) = bounds(1);
        let normalize = |v: f64, a: f64, b: f64| {
            if a == b {
                0.5
            } else {
                ((v - a) / (b - a)) as f32
            }
        };
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 260.), Sense::hover());
        let graph = Rect::from_min_max(
            rect.left_top() + vec2(54., 16.),
            rect.right_bottom() - vec2(24., 34.),
        );
        if !graph.is_positive() {
            return;
        }
        let painter = ui.painter_at(rect);
        let accent = ui.visuals().hyperlink_color;
        let foreground = ui.visuals().text_color();
        for i in 0..=4 {
            let fraction = i as f32 / 4.;
            let py = graph.bottom() - fraction * graph.height();
            painter.hline(
                graph.x_range(),
                py,
                Stroke::new(1_f32, ui.visuals().weak_text_color().gamma_multiply(0.22)),
            );
            let tick = y0 + f64::from(fraction) * (y1 - y0);
            if y0 != y1 || i == 2 {
                painter.text(
                    pos2(graph.left() - 6., py),
                    Align2::RIGHT_CENTER,
                    compact(tick),
                    FontId::monospace(10.),
                    foreground,
                );
            }
            if i % 2 == 0 && (x0 != x1 || i == 2) {
                let raw = x0 + (x1 - x0) * f64::from(fraction);
                painter.text(
                    pos2(
                        graph.left() + fraction * graph.width(),
                        graph.bottom() + 13.,
                    ),
                    Align2::CENTER_CENTER,
                    compact(if self.log_x { 10f64.powf(raw) } else { raw }),
                    FontId::monospace(10.),
                    foreground,
                );
            }
        }
        let pointer = response.hover_pos().unwrap_or(graph.right_center());
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        let mut last = None;
        for (i, p) in points.iter().enumerate() {
            let Some([x, y]) = p else {
                last = None;
                continue;
            };
            let dot = pos2(
                graph.left() + normalize(*x, x0, x1) * graph.width(),
                graph.bottom() - normalize(*y, y0, y1) * graph.height(),
            );
            if let Some(a) = last {
                painter.line_segment([a, dot], Stroke::new(1.6_f32, accent));
            }
            if points.len() < 65 || last.is_none() {
                painter.circle_filled(dot, 2.6, accent);
            }
            let d = (dot.x - pointer.x).abs() + 0.01 * (dot.y - pointer.y).abs();
            if d < distance {
                nearest = Some((i, dot));
                distance = d;
            }
            last = Some(dot);
        }
        if let Some((i, dot)) = nearest {
            painter.circle_filled(dot, 4., accent);
            let value = self
                .x
                .map_or_else(|| (i + 1).to_string(), |n| self.rows[i][n].clone());
            ui.label(format!(
                "{} {}  ·  {} {}",
                self.axis(),
                value,
                self.columns[y],
                self.rows[i][y]
            ));
        }
    }
}
fn compact(n: f64) -> String {
    if n != 0. && !(0.001..10000.).contains(&n.abs()) {
        format!("{n:.1e}")
    } else {
        format!("{n:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

#[test]
fn measured_scale_and_missing_interval_survive() {
    let p = Chart::load("test.csv", b"time,value,label\n0,1,a\n1,,b\n1000,5,c").unwrap();
    assert_eq!(p.points(1), [Some([0., 1.]), None, Some([1000., 5.])]);
    assert_eq!(p.rows[1][2], "b");
    let p = Chart::load("sweep.csv", b"frequency_hz,gain\n1,1\n10,0.8\n100,0.1").unwrap();
    assert_eq!(p.points(1)[1], Some([1., 0.8]));
}
