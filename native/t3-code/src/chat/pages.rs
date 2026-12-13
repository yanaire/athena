use super::*;
use crate::locale::tr;
use crate::{jobs::Jobs, panels::browser::surface::Surface};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

enum Output {
    Waiting(oneshot::Receiver<anyhow::Result<t3_server::BrowserView>>),
    Live(Box<Surface>),
    Failed(PageFailure),
}

// Translate only local states, on paint. Even an identical message from the
// host is still the original error and must not be translated.
enum PageFailure {
    Host(String),
    Open,
    Ended,
}
impl PageFailure {
    fn text(&self) -> &str {
        match self {
            Self::Host(message) => message,
            Self::Open => tr("Could not open the page.", "화면을 열지 못했습니다."),
            Self::Ended => tr("The page connection ended.", "페이지 연결이 끝났습니다."),
        }
    }
}

struct Entry {
    output: Output,
    seen: Instant,
}
#[derive(Default)]
pub(crate) struct Pages {
    thread: String,
    theme: Value,
    views: HashMap<String, Entry>,
    pub compose: Option<String>,
}
pub(super) fn reference(item: &Value) -> Option<&Value> {
    if item["type"] != "dynamic_tool" || item["status"] != "completed" {
        return None;
    }
    let result = &item["output"];
    [
        &result["structuredContent"]["htmlRender"],
        &result["t3McpApp"],
    ]
    .into_iter()
    .find(|meta| meta["attachmentId"].is_string())
}
fn colors(ctx: &egui::Context) -> Value {
    let hex = |c: egui::Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    json!({"appearance":if ctx.style().visuals.dark_mode{"dark"}else{"light"},"colors":{
        "--background":hex(canvas()),"--foreground":hex(ink()),"--muted":hex(side()),"--muted-foreground":hex(muted()),
        "--card":hex(surface()),"--border":hex(border()),"--primary":hex(accent()),"--accent":hex(pale()),
        "--accent-foreground":hex(accent()),"--destructive":hex(error_color()),"--success":hex(success()),
    }})
}
fn measured(data: &Value, width: f32) -> f32 {
    let recommended = rows(data, "heights")
        .iter()
        .filter(|v| v[0].is_number() && v[1].is_number())
        .min_by_key(|v| v[0].as_u64().unwrap_or(0).abs_diff(width as u64))
        .and_then(|v| v[1].as_f64())
        .or(data["height"].as_f64())
        .unwrap_or(340.);
    recommended.clamp(80., 2000.) as f32
}

impl Pages {
    pub fn tick(&mut self, ctx: &egui::Context, jobs: &Jobs, thread: &str) {
        let theme = colors(ctx);
        if self.thread != thread || self.theme != theme {
            self.views.clear();
            self.theme = theme;
            self.thread = thread.to_string();
            jobs.workspace
                .report_inline_theme(thread, self.theme.clone());
        }
        self.views
            .retain(|_, entry| entry.seen.elapsed() < Duration::from_secs(3));
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn report(&self) -> String {
        self.views
            .values()
            .map(|entry| match &entry.output {
                Output::Live(v) => v.report(),
                Output::Failed(e) => e.text().to_owned(),
                Output::Waiting(_) => "queued".into(),
            })
            .collect::<Vec<_>>()
            .join(" / ")
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn ready(&self, app: bool) -> bool {
        self.views.values().any(|entry|matches!(&entry.output,Output::Live(v) if v.ready()&&(!app||v.preferred_height.is_some())))
    }
    fn start(&mut self, ui: &Ui, jobs: &Jobs, thread: &str, key: &str, w: u64, h: u64) {
        let host = jobs.workspace.clone();
        let (sender, rx) = oneshot::channel();
        let repaint = ui.ctx().clone();
        let (thread, item, theme) = (thread.to_owned(), key.to_owned(), self.theme.clone());
        jobs.runtime.spawn(async move {
            let mut sender = sender;
            let result = tokio::select! {
                _=sender.closed()=>return,
                result=host.inline_view(&thread,&item,w,h,theme)=>result
            };
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.views.insert(
            key.into(),
            Entry {
                output: Output::Waiting(rx),
                seen: Instant::now(),
            },
        );
    }
    pub fn show(&mut self, ui: &mut Ui, jobs: &Jobs, thread: &str, item: &Value) {
        let Some(reference) = reference(item) else {
            return;
        };
        let key = s(item, "id");
        let app = reference["server"].is_string();
        let width = ui.available_width().clamp(150., 1000.);
        let height = measured(reference, width);
        let rect = egui::Rect::from_min_size(ui.next_widget_position(), vec2(width, height));
        let visible = ui.is_rect_visible(rect);
        if visible && !self.views.contains_key(key) && self.views.len() < 4 {
            self.start(
                ui,
                jobs,
                thread,
                key,
                width.round() as u64,
                height.round() as u64,
            );
        }
        let mut reload = false;
        if app {
            ui.horizontal_wrapped(|ui| {
                chip(ui, "MCP", accent());
                ui.strong(s(reference, "server"));
                caption(ui, s(reference, "tool"));
                if ui.small_button(tr("Reopen", "다시 열기")).clicked() {
                    reload = true;
                }
            });
        }
        if let Some(entry) = self.views.get_mut(key) {
            if visible {
                entry.seen = Instant::now();
            }
            if let Output::Waiting(rx) = &mut entry.output {
                match rx.try_recv() {
                    Ok(Ok(view)) => {
                        entry.output =
                            Output::Live(Box::new(Surface::new(view, &jobs.runtime, ui.ctx())))
                    }
                    Ok(Err(error)) => {
                        entry.output = Output::Failed(PageFailure::Host(error.to_string()))
                    }
                    Err(oneshot::error::TryRecvError::Closed) => {
                        entry.output = Output::Failed(PageFailure::Open)
                    }
                    Err(_) => {}
                }
            }
            match &mut entry.output {
                Output::Waiting(_) => loading(ui, width, height),
                Output::Live(view) => {
                    view.tick(ui.ctx());
                    if view.app_request.is_object() {
                        consent(ui, view, &mut self.compose);
                    }
                    view.dialog(ui);
                    if !view.error.is_empty() {
                        ui.colored_label(error_color(), &view.error);
                    }
                    if view.active() {
                        let height = view.preferred_height.unwrap_or(height).clamp(80., 2000.);
                        view.show(ui, vec2(width, height), true);
                    } else {
                        entry.output = Output::Failed(PageFailure::Ended);
                    }
                }
                Output::Failed(error) => {
                    ui.strong(reference["title"].as_str().unwrap_or(tr("App", "앱")));
                    caption(ui, error.text());
                    if ui.button(tr("Reopen", "다시 열기")).clicked() {
                        reload = true;
                    }
                }
            }
        } else if visible {
            if ui.button(tr("Open this result", "이 결과 열기")).clicked() {
                if let Some(old) = self
                    .views
                    .iter()
                    .min_by_key(|(_, e)| e.seen)
                    .map(|(k, _)| k.clone())
                {
                    self.views.remove(&old);
                }
                self.start(ui, jobs, thread, key, width as u64, height as u64);
            }
        } else {
            ui.allocate_space(rect.size());
        }
        if reload {
            self.views.remove(key);
        }
    }
}
fn loading(ui: &mut Ui, width: f32, height: f32) {
    ui.allocate_ui_with_layout(
        vec2(width, height),
        Layout::centered_and_justified(egui::Direction::LeftToRight),
        |ui| {
            ui.add(egui::Spinner::new());
        },
    );
}
fn save(payload: &Value, name: &str) -> anyhow::Result<bool> {
    let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() else {
        return Ok(false);
    };
    anyhow::ensure!(!path.is_symlink(), "심볼릭 링크에 저장할 수 없습니다.");
    let bytes = if let Some(blob) = payload["blob"].as_str() {
        STANDARD.decode(blob)?
    } else {
        s(payload, "text").as_bytes().to_vec()
    };
    std::fs::write(path, bytes)?;
    Ok(true)
}
fn consent(ui: &mut Ui, view: &mut Surface, compose: &mut Option<String>) {
    let request = &view.app_request;
    let kind = s(request, "kind");
    let text = s(request, "text");
    let label = match kind {
        "link" => tr("Open in browser", "브라우저에서 열기"),
        "message" => tr("Add to draft", "작성창에 추가"),
        "download" => tr("Save file…", "파일 저장…"),
        _ => tr("Allow tool call", "도구 실행 허용"),
    };
    let mut decision = None;
    card().show(ui, |ui| {
        ui.strong(tr("App request", "앱 요청"));
        egui::ScrollArea::vertical()
            .max_height(136.)
            .show(ui, |ui| {
                ui.label(text);
                if kind == "tool" {
                    ui.monospace(request["payload"].to_string());
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui.button(label).clicked() {
                decision = Some(true);
            }
            if ui.button(tr("Decline", "거절")).clicked() {
                decision = Some(false);
            }
        });
    });
    if let Some(mut accept) = decision {
        if accept {
            match kind {
                "link" => ui.ctx().open_url(egui::OpenUrl::new_tab(text)),
                "message" => *compose = Some(text.to_string()),
                "download" => match save(&request["payload"], text) {
                    Ok(done) => accept = done,
                    Err(error) => {
                        view.error = error.to_string();
                        accept = false;
                    }
                },
                _ => {}
            }
        }
        view.event(json!({"type":"appDecision","key":request["key"],"accept":accept}));
        view.app_request = Value::Null;
    }
}
