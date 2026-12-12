use super::*;
use chrono::{Days, Utc};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Metrics {
    update_version: String,
    nightly: bool,
    prepared: Value,
    pub(super) collector: Option<Collector>,
    pub(crate) triage: Option<String>,
    pub(super) release: Value,
    usage: Value,
    history: Value,
    processes: Value,
    storage: Value,
    traces: Value,
    report: Value,
    days: u64,
    filter: String,
    last: Option<Instant>,
    confirm: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Collector {
    urls: [String; 3],
    current: usize,
    checked: Option<usize>,
    response: Value,
    reveal: bool,
}

fn size(v: &Value, key: &str) -> String {
    let n = v[key].as_f64().unwrap_or_default();
    if n > 1024. * 1024. * 1024. {
        format!("{:.1} GB", n / (1024. * 1024. * 1024.))
    } else {
        format!("{:.1} MB", n / (1024. * 1024.))
    }
}

fn chart(ui: &mut Ui, series: &[f64], suffix: &str) {
    if series.is_empty() {
        return;
    }
    let high = series.iter().copied().fold(0.0, f64::max).max(0.01);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 106.), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 6, side());
    let rect = rect.shrink(8.);
    let x = rect.width() / series.len() as f32;
    for (i, value) in series.iter().enumerate() {
        let min = egui::pos2(
            rect.left() + x * i as f32,
            rect.bottom() - (value / high) as f32 * rect.height(),
        );
        let size = vec2((x - 2.).max(1.), (rect.bottom() - min.y).max(1.));
        p.rect_filled(egui::Rect::from_min_size(min, size), 2, accent());
    }
    if let Some(pos) = r.hover_pos() {
        let i = ((pos.x - rect.left()) / x).floor() as usize;
        if let Some(value) = series.get(i) {
            r.on_hover_text(format!("{value:.1} {suffix}"));
        }
    }
}

impl App {
    pub fn receive_metrics(&mut self, job: Job, data: Value) {
        let m = &mut self.settings.metrics;
        match job {
            Job::Collector => {
                if let Some(form) = &mut m.collector {
                    form.response = data;
                }
            }
            Job::Release => m.release = data,
            Job::NativeUpdate => m.prepared = data,
            Job::Triage => {
                if self.jobs.busy(Job::Create) || self.tools.dirty() {
                    self.error = Some("파일을 저장하고 다시 시도해 주세요.".into());
                    return;
                }
                let prompt = s(&data, "prompt").to_owned();
                self.create_in(
                    self.project.clone(),
                    json!({"type":"root"}),
                    "T3 Code 문제 진단",
                );
                if self.jobs.busy(Job::Create) {
                    self.settings.metrics.triage = Some(prompt);
                    self.settings.visible = false;
                }
            }
            Job::Usage => m.usage = data,
            Job::Telemetry => m.history = data,
            Job::ProcessInfo => m.processes = data,
            Job::Traces => m.traces = data,
            Job::Storage => m.storage = data,
            Job::Maintenance => {
                m.report = data;
                self.refresh_metrics();
            }
            _ => {}
        }
    }

    pub fn load_usage(&mut self) {
        let m = &mut self.settings.metrics;
        if m.days == 0 {
            m.days = 7;
        }
        let end = Utc::now().date_naive();
        let start = end - Days::new(m.days.saturating_sub(1));
        self.load(
            Job::Usage,
            "server.getUsageSummary",
            json!({"sinceDay":start.to_string(),"untilDay":end.to_string(),"timeZone":"UTC"}),
        );
    }

    pub fn refresh_metrics(&mut self) {
        self.settings.metrics.last = Some(Instant::now());
        self.load(Job::System, "server.getHostResources", json!({}));
        self.load(Job::ProcessInfo, "server.getProcessDiagnostics", json!({}));
        self.load(
            Job::Telemetry,
            "server.getResourceTelemetryHistory",
            json!({"windowMs":600_000,"bucketMs":5000}),
        );
        self.load(Job::Storage, "server.getDatabaseStorage", json!({}));
        self.load(Job::Traces, "server.getTraceDiagnostics", json!({}));
    }

    pub fn usage_screen(&mut self, ui: &mut Ui) {
        if self.account_screen(ui) {
            return;
        }
        let m = &mut self.settings.metrics;
        heading(ui, "사용량");
        let mut reload = false;
        ui.horizontal_wrapped(|ui| {
            for (days, title) in [(1, "오늘"), (7, "7일"), (30, "30일"), (90, "90일")] {
                reload |= ui.selectable_value(&mut m.days, days, title).clicked();
            }
            ui.add(
                egui::TextEdit::singleline(&mut m.filter)
                    .desired_width(155.)
                    .hint_text("모델 검색"),
            );
            reload |= button(ui, Icon::Refresh, "", false).clicked();
        });
        if reload {
            self.load_usage();
            return;
        }
        if self.jobs.busy(Job::Usage) {
            ui.spinner();
            return;
        }
        let query = m.filter.to_lowercase();
        caption(
            ui,
            &format!(
                "{} – {}  ·  UTC  ·  이 프로필에 기록된 대화",
                s(&m.usage, "sinceDay"),
                s(&m.usage, "untilDay")
            ),
        );
        let mut days = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut tokens = 0u64;
        let mut cost = 0.;
        let mut unknown = 0;
        for b in rows(&m.usage, "buckets") {
            let model = format!("{}  /  {}", s(b, "provider"), s(b, "model"));
            if !model.to_lowercase().contains(&query) {
                continue;
            }
            let totals = &b["totals"];
            let n = |key: &str| totals[key].as_u64().unwrap_or_default();
            let input =
                n("uncachedInputTokens") + n("cachedInputTokens") + n("cacheCreationTokens");
            let output = n("outputTokens");
            tokens += input + output;
            let unpriced = b["unpricedRecords"].as_u64().unwrap_or_default();
            unknown += unpriced;
            let value = b["costUsd"].as_f64().unwrap_or_default();
            cost += value;
            *days.entry(s(b, "day")).or_insert(0.) += (input + output) as f64;
            let model = models.entry(model).or_insert((0, 0, 0., 0));
            model.0 += input;
            model.1 += output;
            model.2 += value;
            model.3 += unpriced;
        }
        if models.is_empty() {
            caption(ui, "이 기간에 제공자가 보고한 사용량이 없습니다.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            chip(ui, &format!("{tokens} 토큰"), accent());
            chip(ui, &format!("확인된 비용 \u{24}{cost:.4}"), success());
            if unknown > 0 {
                caption(ui, &format!("비용 미확인 {unknown}건 제외"));
            }
        });
        let values = days.values().copied().collect::<Vec<_>>();
        chart(ui, &values, "토큰");
        egui::Grid::new("usage")
            .min_col_width(103.)
            .striped(true)
            .show(ui, |ui| {
                for h in ["모델", "입력", "출력", "비용"] {
                    ui.strong(h);
                }
                ui.end_row();
                for (name, (input, output, cost, missing)) in models {
                    ui.label(name);
                    ui.label(input.to_string());
                    ui.label(output.to_string());
                    ui.label(if missing > 0 && cost == 0. {
                        "미확인".into()
                    } else {
                        format!("\u{24}{cost:.4}")
                    });
                    ui.end_row();
                }
            });
    }

    pub fn diagnostics_screen(&mut self, ui: &mut Ui) {
        if self
            .settings
            .metrics
            .last
            .is_none_or(|t| t.elapsed() > Duration::from_secs(3))
            && !self.jobs.busy(Job::Telemetry)
        {
            self.refresh_metrics();
        }
        ui.ctx().request_repaint_after(Duration::from_secs(3));
        let m = &mut self.settings.metrics;
        let processes = &m.processes;
        heading(ui, "실행 중인 프로세스");
        ui.horizontal_wrapped(|ui| {
            chip(
                ui,
                &format!(
                    "CPU {:.1}%",
                    processes["totalCpuPercent"].as_f64().unwrap_or_default()
                ),
                accent(),
            );
            chip(
                ui,
                &format!("메모리 {}", size(processes, "totalRssBytes")),
                success(),
            );
            caption(ui, "최근 10분 · 진단 창이 열려 있는 동안 갱신");
        });
        let series = rows(&m.history, "buckets")
            .iter()
            .map(|b| b["avgCpuPercent"].as_f64().unwrap_or_default())
            .collect::<Vec<_>>();
        chart(ui, &series, "% CPU");
        egui::Grid::new("processes")
            .min_col_width(96.)
            .striped(true)
            .show(ui, |ui| {
                for title in ["PID", "프로그램", "CPU", "메모리", "실행 시간"] {
                    ui.strong(title);
                }
                ui.end_row();
                for p in rows(processes, "processes") {
                    ui.monospace(p["pid"].to_string());
                    ui.label(s(p, "name"));
                    ui.label(format!(
                        "{:.1}%",
                        p["cpuPercent"].as_f64().unwrap_or_default()
                    ));
                    ui.label(size(p, "rssBytes"));
                    ui.label(s(p, "elapsed"));
                    ui.end_row();
                }
            });
        ui.separator();
        heading(ui, "저장 공간");
        caption(
            ui,
            &format!(
                "데이터베이스 {} · 회수 가능 {} · 남은 디스크 {}",
                size(&m.storage, "databaseBytes"),
                size(&m.storage, "reclaimableBytes"),
                size(&self.settings.info, "diskFreeBytes")
            ),
        );
        if let Some(method) = m.confirm {
            caption(
                ui,
                if method == "server.runStorageCleanup" {
                    "30일이 지난 앱 생성 로그와 캡처를 삭제합니다."
                } else {
                    "SQLite 파일을 다시 작성해 빈 공간을 회수합니다."
                },
            );
            let mut run = false;
            ui.horizontal(|ui| {
                if ui.button("취소").clicked() {
                    m.confirm = None;
                }
                if ui.button("확인").clicked() {
                    m.confirm = None;
                    run = true;
                }
            });
            if run {
                self.load(Job::Maintenance, method, json!({}));
                return;
            }
        } else {
            ui.horizontal(|ui| {
                if ui.button("오래된 파일 정리…").clicked() {
                    m.confirm = Some("server.runStorageCleanup");
                }
                if ui.button("데이터베이스 압축…").clicked() {
                    m.confirm = Some("server.reclaimDatabaseSpace");
                }
            });
        }
        if !m.report.is_null() {
            caption(
                ui,
                &format!(
                    "정리한 파일 {}개 · {}",
                    m.report["counts"]["removed"],
                    size(&m.report, "bytesFreed")
                ),
            );
        }
        egui::CollapsingHeader::new("작업별 응답 시간").show(ui, |ui| {
            for span in rows(&m.traces, "topSpansByCount") {
                caption(
                    ui,
                    &format!(
                        "{}  ·  {}회  ·  {:.1} ms  ·  실패 {}회",
                        s(span, "name"),
                        span["count"],
                        span["averageDurationMs"].as_f64().unwrap_or_default(),
                        span["failureCount"]
                    ),
                );
            }
        });
    }
}
impl App {
    pub(crate) fn collector_form(&mut self) {
        let cfg = &self.config["settings"]["observability"];
        self.settings.metrics.collector = Some(Collector {
            urls: ["otlpTracesUrl", "otlpMetricsUrl", "otlpLogsUrl"]
                .map(|key| s(cfg, key).to_owned()),
            ..Default::default()
        });
    }

    pub(super) fn diagnostic_actions(&mut self, ui: &mut Ui) {
        let updates_allowed = !lock_note(ui, Policy::from_config(&self.config).denial("updates"));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.jobs.busy(Job::Triage) && !self.jobs.busy(Job::Create),
                    egui::Button::new("문제 진단 대화 준비"),
                )
                .on_hover_text("최근 요청 통계를 기록하고 새 대화에 진단용 초안을 만듭니다.")
                .clicked()
            {
                self.load(
                    Job::Triage,
                    "server.prepareTriage",
                    json!({"client":{"os":std::env::consts::OS,
                    "surface":"desktop","appVersion":env!("CARGO_PKG_VERSION")}}),
                );
            }
            if button(
                ui,
                Icon::Settings,
                "OTLP 수집기",
                self.settings.metrics.collector.is_some(),
            )
            .clicked()
            {
                if self.settings.metrics.collector.is_some() {
                    self.settings.metrics.collector = None;
                } else {
                    self.collector_form();
                }
            }
            if ui
                .add_enabled(
                    updates_allowed && !self.jobs.busy(Job::Release),
                    egui::Button::new("T3 원본 버전 조회"),
                )
                .clicked()
            {
                self.load(
                    Job::Release,
                    "server.getNpmRelease",
                    json!({"spec":"latest"}),
                );
            }
            if let Some(version) = self.settings.metrics.release["version"].as_str() {
                chip(ui, &format!("npm · {version}"), muted());
            }
        });
        if updates_allowed
            && self.config["environment"]["capabilities"]["serverSelfUpdate"].is_string()
        {
            self.native_update(ui);
        }
        if let Some(form) = &mut self.settings.metrics.collector {
            let mut test = None;
            let mut save = None;
            egui::Frame::new().fill(side()).corner_radius(8).inner_margin(12.).show(ui,|ui|{
                ui.strong("원격 진단 데이터 전송");
                caption(ui,"주소를 저장하면 요청 이름과 처리 시간, 성공 여부를 전송합니다. 비워 두면 전송하지 않습니다.");
                ui.horizontal_wrapped(|ui|{
                    for (i,name) in ["트레이스","메트릭","로그"].iter().enumerate(){
                        ui.selectable_value(&mut form.current,i,*name);
                        if !form.urls[i].is_empty(){ui.colored_label(success(),"●");}
                    }
                });
                let i=form.current;
                let policy=Policy::from_config(&self.config);
                let fields = ["otlpTracesUrl","otlpMetricsUrl","otlpLogsUrl"];
                let locked=lock_note(ui,policy.setting(&format!("observability.{}",fields[i])));
                let busy=self.jobs.busy(Job::Collector);
                ui.horizontal_wrapped(|ui|{
                    let field=egui::TextEdit::singleline(&mut form.urls[i]).hint_text(format!("http://localhost:4318/v1/{}",["traces","metrics","logs"][i]))
                        .password(!form.reveal).desired_width((ui.available_width()-85.).max(140.));
                    if ui.add_enabled(!busy&&!locked,field).changed(){form.checked=None;}
                    ui.checkbox(&mut form.reveal,"표시");
                });
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(!busy&&!locked&&!form.urls[i].trim().is_empty(),egui::Button::new("연결 테스트")).clicked(){
                        test=Some(json!({"signal":(["traces","metrics","logs"][i]),"url":form.urls[i].trim()}));
                        form.checked=Some(i);form.response=Value::Null;
                    }
                    if busy{ui.spinner();}
                    if form.checked==Some(i){
                        let result=&form.response;
                        match s(result,"_tag"){
                            "Accepted"=>chip(ui,&format!("응답 {} ms",result["latencyMs"]),success()),
                            "Rejected"=>chip(ui,&format!("HTTP {}",result["status"]),error_color()),
                            "Unreachable"=>chip(ui,if result["timedOut"]==true{"시간 초과"}else{"연결할 수 없음"},error_color()),
                            _=>{}
                        }
                    }
                    if ui.add_enabled(!busy&&!locked&&!self.jobs.busy(Job::Settings),egui::Button::new("주소 저장")).clicked(){
                        let mut data=json!({});
                        for (field,url) in fields.into_iter().zip(&form.urls) {
                            if policy.setting(&format!("observability.{field}")).is_none() {
                                data[field]=json!(url.trim());
                            }
                        }
                        save=Some(json!({"patch":{"observability":data}}));
                    }
                });
            });
            if let Some(input) = test {
                self.load(Job::Collector, "server.checkOtlpEndpoint", input);
            }
            if let Some(input) = save {
                self.settings.metrics.collector = None;
                self.load(Job::Settings, "server.updateSettings", input);
            }
        }
    }
}
impl App {
    fn native_update(&mut self, ui: &mut Ui) {
        let busy = self.jobs.busy(Job::NativeUpdate);
        let data = &mut self.settings.metrics;
        let mut action = None;
        ui.collapsing("Rust 앱 업데이트", |ui| {
            caption(
                ui,
                "설정된 배포처의 디지털 서명과 파일을 확인한 다음, 설치 시 앱을 재시작합니다.",
            );
            if busy {
                ui.spinner();
                return;
            }
            if let Some(token) = data.prepared["desktopUpdateToken"]
                .as_str()
                .map(str::to_owned)
            {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!(
                        "{} 설치 준비 완료",
                        s(&data.prepared, "targetVersion")
                    ));
                    if ui
                        .add_enabled(!self.tools.dirty(), egui::Button::new("적용 후 재시작"))
                        .clicked()
                    {
                        action = Some(("server.commitDesktopUpdate", json!({"requestId":token})));
                    }
                    if ui.button("닫기").clicked() {
                        data.prepared = Value::Null;
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut data.update_version)
                            .desired_width(156.)
                            .hint_text("버전 번호"),
                    );
                    let nightly =
                        !lock_note(ui, Policy::from_config(&self.config).denial("nightly"));
                    if !nightly {
                        data.nightly = false;
                    }
                    ui.add_enabled(nightly, egui::Checkbox::new(&mut data.nightly, "Nightly"));
                    if ui
                        .add_enabled(
                            !data.update_version.trim().is_empty(),
                            egui::Button::new("다운로드 및 검증"),
                        )
                        .clicked()
                    {
                        action = Some((
                            "server.updateServer",
                            json!({"targetVersion":data.update_version.trim(),
                            "channel":if data.nightly{"nightly"}else{"latest"},"stageOnly":true}),
                        ));
                    }
                });
            }
        });
        if let Some((method, input)) = action {
            self.load(Job::NativeUpdate, method, input);
        }
    }
}
