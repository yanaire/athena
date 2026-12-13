use super::*;
use crate::locale::{message, tr};
mod usage;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Metrics {
    update_version: String,
    nightly: bool,
    prepared: Value,
    pub(super) collector: Option<Collector>,
    pub(crate) triage: Option<String>,
    pub(super) release: Value,
    usage: usage::Usage,
    history: Value,
    processes: Value,
    storage: Value,
    traces: Value,
    report: Value,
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
                    self.error = Some(
                        tr(
                            "Save your file and try again.",
                            "파일을 저장하고 다시 시도해 주세요.",
                        )
                        .into(),
                    );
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
        heading(ui, tr("Running processes", "실행 중인 프로세스"));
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
                &message!("Memory {}", "메모리 {}", size(processes, "totalRssBytes")),
                success(),
            );
            caption(
                ui,
                tr(
                    "Last 10 minutes · Updates while Diagnostics is open",
                    "최근 10분 · 진단 창이 열려 있는 동안 갱신",
                ),
            );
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
                for title in [
                    "PID",
                    tr("Process", "프로그램"),
                    "CPU",
                    tr("Memory", "메모리"),
                    tr("Elapsed", "실행 시간"),
                ] {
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
        heading(ui, tr("Storage", "저장 공간"));
        caption(
            ui,
            &message!(
                "Database {} · Reclaimable {} · Free disk space {}",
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
                    tr(
                        "Delete app-generated logs and captures older than 30 days?",
                        "30일이 지난 앱 생성 로그와 캡처를 삭제합니다.",
                    )
                } else {
                    tr(
                        "Rewrite the SQLite file to reclaim unused space?",
                        "SQLite 파일을 다시 작성해 빈 공간을 회수합니다.",
                    )
                },
            );
            let mut run = false;
            ui.horizontal(|ui| {
                if ui.button(tr("Cancel", "취소")).clicked() {
                    m.confirm = None;
                }
                if ui.button(tr("Confirm", "확인")).clicked() {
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
                if ui
                    .button(tr("Clean up old files…", "오래된 파일 정리…"))
                    .clicked()
                {
                    m.confirm = Some("server.runStorageCleanup");
                }
                if ui
                    .button(tr("Compact database…", "데이터베이스 압축…"))
                    .clicked()
                {
                    m.confirm = Some("server.reclaimDatabaseSpace");
                }
            });
        }
        if !m.report.is_null() {
            caption(
                ui,
                &message!(
                    "Files removed: {} · {}",
                    "정리한 파일 {}개 · {}",
                    m.report["counts"]["removed"],
                    size(&m.report, "bytesFreed")
                ),
            );
        }
        egui::CollapsingHeader::new(tr("Trace diagnostics", "작업별 응답 시간"))
            .id_salt("작업별 응답 시간")
            .show(ui, |ui| {
                for span in rows(&m.traces, "topSpansByCount") {
                    caption(
                        ui,
                        &message!(
                            "{}  ·  Count: {}  ·  {:.1} ms  ·  Failures: {}",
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
                    egui::Button::new(tr("Prepare triage thread","문제 진단 대화 준비")),
                )
                .on_hover_text(tr("Record recent request statistics and create an unsent diagnostic draft in a new thread.","최근 요청 통계를 기록하고 새 대화에 진단용 초안을 만듭니다."))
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
                tr("OTLP collector","OTLP 수집기"),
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
                    egui::Button::new(tr("Check upstream T3 version","T3 원본 버전 조회")),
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
                ui.strong(tr("OpenTelemetry export","원격 진단 데이터 전송"));
                caption(ui,tr("Saving an endpoint sends request names, durations and success or failure status to it. Leave it blank to disable export.","주소를 저장하면 요청 이름과 처리 시간, 성공 여부를 전송합니다. 비워 두면 전송하지 않습니다."));
                ui.horizontal_wrapped(|ui|{
                    for (i,name) in [tr("Traces","트레이스"),tr("Metrics","메트릭"),tr("Logs","로그")].iter().enumerate(){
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
                    ui.checkbox(&mut form.reveal,tr("Show","표시"));
                });
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(!busy&&!locked&&!form.urls[i].trim().is_empty(),egui::Button::new(tr("Test connection","연결 테스트"))).clicked(){
                        test=Some(json!({"signal":(["traces","metrics","logs"][i]),"url":form.urls[i].trim()}));
                        form.checked=Some(i);form.response=Value::Null;
                    }
                    if busy{ui.spinner();}
                    if form.checked==Some(i){
                        let result=&form.response;
                        match s(result,"_tag"){
                            "Accepted"=>chip(ui,&message!("Response: {} ms","응답 {} ms",result["latencyMs"]),success()),
                            "Rejected"=>chip(ui,&format!("HTTP {}",result["status"]),error_color()),
                            "Unreachable"=>chip(ui,if result["timedOut"]==true{tr("Timed out","시간 초과")}else{tr("Unreachable","연결할 수 없음")},error_color()),
                            _=>{}
                        }
                    }
                    if ui.add_enabled(!busy&&!locked&&!self.jobs.busy(Job::Settings),egui::Button::new(tr("Save endpoints","주소 저장"))).clicked(){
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
        egui::CollapsingHeader::new(tr("Update the Rust app","Rust 앱 업데이트")).id_salt("Rust 앱 업데이트").show(ui, |ui| {
            caption(
                ui,
                tr("The app verifies the file and digital signature from the configured source, then restarts to install the update.","설정된 배포처의 디지털 서명과 파일을 확인한 다음, 설치 시 앱을 재시작합니다."),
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
                    ui.strong(message!("{} is ready to install","{} 설치 준비 완료",
                        s(&data.prepared, "targetVersion")
                    ));
                    if ui
                        .add_enabled(!self.tools.dirty(), egui::Button::new(tr("Apply and restart","적용 후 재시작")))
                        .clicked()
                    {
                        action = Some(("server.commitDesktopUpdate", json!({"requestId":token})));
                    }
                    if ui.button(tr("Close","닫기")).clicked() {
                        data.prepared = Value::Null;
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut data.update_version)
                            .desired_width(156.)
                            .hint_text(tr("Version number","버전 번호")),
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
                            egui::Button::new(tr("Download and verify","다운로드 및 검증")),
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
