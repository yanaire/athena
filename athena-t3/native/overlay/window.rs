//! Results share the existing right panel. Each view belongs to one thread.
//! Dropping the view on switch detaches any late I/O completion.
mod reader;
#[cfg(test)]
mod ui_test;
use crate::{app::App, panels::Panel};
use anyhow::{Context as _, Result};
use athena_t3_native::{
    AttachmentType, OutputIndex, Reading, Receipt, TurnActivity, results_for_turn,
    views::{self, Document, Paper, Shelf, Viewer},
};
use egui::{Context, Ui};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

enum Event {
    None,
    Back,
    Shelf,
    List,
    Progress,
    Store,
    ReadBook(String),
    Remove(String),
    Output(Receipt),
    Import(PathBuf),
    Draft(String),
    Pin(AttachmentType, Vec<u8>, String),
}

type Pending<T> = Option<Receiver<Result<T>>>;
#[derive(Default)]
pub struct ResearchView {
    read: Pending<OutputIndex>,
    open: Pending<Document>,
    import: Pending<usize>,
    attachment: Pending<String>,
    index: Option<OutputIndex>,
    file: Option<Document>,
    shelf: Option<Shelf>,
    books: Vec<Reading>,
    bookcase: views::Bookcase,
    in_shelf: bool,
    refresh: bool,
    error: Option<String>,
}

fn receive<T>(rx: &mut Pending<T>) -> Option<Result<T>> {
    let result = match rx.as_ref()?.try_recv() {
        Ok(response) => response,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("연구 자료를 불러오지 못했습니다.")),
    };
    *rx = None;
    Some(result)
}

impl ResearchView {
    fn list(&mut self) -> Result<()> {
        self.books = self
            .shelf
            .as_ref()
            .context("서재를 열 수 없습니다.")?
            .entries()?;
        self.bookcase.cancel_remove();
        Ok(())
    }
    fn progress(&mut self) -> Result<()> {
        if let Some(file) = &self.file
            && file.stored
            && let Viewer::Paper(p) = &file.viewer
        {
            self.shelf
                .as_ref()
                .context("서재를 열 수 없습니다.")?
                .update(p)?;
        }
        Ok(())
    }
    fn render(&mut self, ui: &mut Ui, activity: TurnActivity) -> Result<Event> {
        if let Some(message) = self.error.clone() {
            ui.colored_label(ui.visuals().warn_fg_color, message);
            if ui.button("다시 확인").clicked() {
                self.error = None;
                self.refresh = true;
                self.progress()?;
            }
        }
        if self.open.is_some()
            || self.import.is_some()
            || self.attachment.is_some()
            || self.read.is_some() && self.index.is_none()
        {
            ui.spinner();
            return Ok(Event::None);
        }
        if let Some(file) = &mut self.file {
            return reader::show(file, ui);
        }
        let mut event = Event::None;
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(!self.in_shelf, "대화 결과").clicked() {
                event = Event::List;
            }
            if ui
                .selectable_label(self.in_shelf, "프로젝트 서재")
                .clicked()
            {
                event = Event::Shelf;
            }
            if ui
                .button(if self.in_shelf {
                    "책 추가"
                } else {
                    "파일 열기"
                })
                .clicked()
            {
                let dialog = rfd::FileDialog::new().add_filter(
                    "논문",
                    &["pdf", "md", "markdown", "txt", "athenabook", "athenashelf"],
                );
                let dialog = if self.in_shelf {
                    dialog
                } else {
                    dialog.add_filter("실험과 모델", &["csv", "tsv", "json", "stp", "step", "stl"])
                };
                if let Some(path) = dialog.pick_file() {
                    event = Event::Import(path);
                }
            }
        });
        ui.separator();
        if self.in_shelf {
            ui.weak("같은 프로젝트의 대화에서 함께 보는 개인 사본입니다.");
            if let Some(action) = self.bookcase.show(ui, &self.books) {
                event = match action {
                    views::BookAction::Open(id) => Event::ReadBook(id),
                    views::BookAction::Remove(id) => Event::Remove(id),
                };
            }
        } else if let Some(index) = &self.index {
            ui.weak("이 대화에만 연결된 자료입니다.");
            if activity == TurnActivity::Idle
                && index
                    .study
                    .as_ref()
                    .is_some_and(|s| !matches!(s.status.as_str(), "completed" | "cancelled"))
                && ui.button("대화에서 이어가기").clicked()
            {
                event = Event::Draft(
                    "아테나 연구 상태와 저장된 근거를 확인하고 중복 실험 없이 이어서 진행해 줘."
                        .into(),
                );
            }
            if let Some(receipt) = results_for_turn(ui, index, activity) {
                event = Event::Output(receipt);
            }
        }
        Ok(event)
    }
}

impl App {
    fn research_enabled(&self) -> bool {
        !self.plan
            && crate::app::rows(&self.config, "providers").iter().any(|p| {
                p["instanceId"] == self.provider
                    && matches!(p["driver"].as_str(), Some("codex" | "claudeAgent"))
                    && p["enabled"] == true
                    && p["installed"] == true
            })
    }

    // Keep T3's ordinary coding welcome and controls for other providers.
    pub fn research_welcome(&mut self, ui: &mut Ui) -> bool {
        if !self.research_enabled() {
            return false;
        }
        let height = ui.available_height();
        let wide = ui.available_width() > 430.;
        ui.add_space(((height - 245.) * 0.5).max(0.));
        ui.vertical_centered(|ui|{
            if height>270.{
                ui.add(egui::Image::new((self.logo.id(), egui::vec2(60.,60.))).corner_radius(14));
                ui.add_space(12.);
            }
            ui.label(egui::RichText::new("무엇을 연구할까요?").strong().size(if wide{28.}else{21.}));
            if height>136.{
                ui.add_space(6.);
                ui.label("주제를 쓰거나 결과물 탭에서 논문, 측정 자료, CAD 파일을 여세요.");
                ui.add_space(8.);
                ui.menu_button("예시를 입력창에 넣기",|ui|{
                    for (title,prompt) in [
                        ("문헌 검토","센서의 결측치를 처리하는 방법을 논문에서 찾아 비교해 줘. 원문에서 확인한 내용과 추론을 구분해 줘."),
                        ("필터 설계","차단 주파수 1 kHz인 RC 저역통과 필터를 설계하고 주파수 응답을 비교해 줘."),
                        ("프로젝트 파악","현재 프로젝트의 구조와 주요 진입점을 설명해 줘."),
                    ]{
                        if ui.button(title).clicked(){
                            self.research_draft(prompt);
                            ui.close();
                        }
                    }
                });
            }
            if height>220.{
                ui.add_space(8.);
                ui.weak(format!("{} · 실험 전에 승인을 요청합니다.",crate::app::s(self.project_row(),"title")));
            }
        });
        true
    }
    pub fn refresh_research(&mut self) {
        self.tools.research.refresh = true;
    }

    pub fn poll_research(&mut self, ctx: &Context) {
        let view = &mut self.tools.research;
        if self.thread.is_empty() || self.detail["thread"]["id"] != self.thread {
            *view = ResearchView::default();
            return;
        }
        if let Some(response) = receive(&mut view.read) {
            match response {
                Ok(index) => {
                    if self.tools.panel == Panel::None
                        && view
                            .index
                            .as_ref()
                            .is_some_and(|old| index.outputs.len() > old.outputs.len())
                    {
                        self.tools.panel = Panel::Research;
                    }
                    view.index = Some(index);
                }
                Err(error) => {
                    view.index = None;
                    view.file = None;
                    view.open = None;
                    view.error = Some(error.to_string());
                }
            }
        }
        if let Some(result) = receive(&mut view.import) {
            view.in_shelf = true;
            if let Err(error) = result.and_then(|_| view.list()) {
                view.error = Some(error.to_string());
            }
        }
        if let Some(response) = receive(&mut view.open) {
            match response {
                Ok(mut file) => {
                    view.in_shelf = file.stored;
                    if let Viewer::Paper(p) = &mut file.viewer {
                        p.opened();
                    }
                    view.file = Some(file);
                    if let Err(error) = view.progress() {
                        view.error = Some(error.to_string());
                    }
                }
                Err(error) => view.error = Some(error.to_string()),
            }
        }
        if view.refresh && view.read.is_none() {
            view.refresh = false;
            let (tx, rx) = mpsc::channel();
            view.read = Some(rx);
            let workspace = self.jobs.workspace.clone();
            let thread = self.thread.clone();
            let ctx = ctx.clone();
            self.jobs.runtime.spawn(async move {
                let read = async {
                    let session = t3_server::athena::connect_research(workspace, &thread).await?;
                    session.outputs().await
                };
                let _ = tx.send(read.await);
                ctx.request_repaint();
            });
        }
        if let Some(response) = receive(&mut view.attachment) {
            match response {
                Ok(text) => self.research_draft(&text),
                Err(error) => view.error = Some(error.to_string()),
            }
        }
    }

    fn research_draft(&mut self, text: &str) {
        if !self.draft.text.is_empty() {
            self.draft.text.push_str("\n\n");
        }
        self.draft.text.push_str(text);
        // A maximized viewer hides the composer. Show the draft for review.
        self.commands.maximized = false;
        self.focus = true;
    }

    fn open_research(
        &mut self,
        ctx: &Context,
        load: impl Future<Output = Result<Document>> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.tools.research.open = Some(rx);
        let ctx = ctx.clone();
        self.jobs.runtime.spawn(async move {
            let _ = tx.send(load.await);
            ctx.request_repaint();
        });
    }

    fn project_shelf(&mut self) -> Result<Shelf> {
        let view = &mut self.tools.research;
        if let Some(shelf) = &view.shelf {
            return Ok(shelf.clone());
        }
        let shelf = t3_server::athena::bookshelf(&self.jobs.workspace, &self.project)?;
        view.shelf = Some(shelf.clone());
        Ok(shelf)
    }

    fn research_event(&mut self, ctx: &Context, event: Event) -> Result<()> {
        match event {
            Event::None => {}
            Event::Back => {
                let view = &mut self.tools.research;
                if view.in_shelf {
                    view.list()?;
                }
                view.file = None;
            }
            Event::List => self.tools.research.in_shelf = false,
            Event::Shelf => {
                self.project_shelf()?;
                self.tools.research.list()?;
                self.tools.research.in_shelf = true;
            }
            Event::ReadBook(id) => {
                let shelf = self.project_shelf()?;
                self.open_research(ctx, async move {
                    tokio::task::spawn_blocking(move || shelf.open(&id).map(Document::book)).await?
                });
            }
            Event::Progress => self.tools.research.progress()?,
            Event::Store => {
                let shelf = self.project_shelf()?;
                let file = self
                    .tools
                    .research
                    .file
                    .take()
                    .context("선택된 자료가 없습니다.")?;
                self.open_research(ctx, async move {
                    tokio::task::spawn_blocking(move || file.save_to(&shelf)).await?
                });
            }
            Event::Remove(id) => {
                self.project_shelf()?.remove(&id)?;
                self.tools.research.list()?;
            }
            Event::Draft(text) => self.research_draft(&text),
            Event::Output(receipt) => {
                let workspace = self.jobs.workspace.clone();
                let thread = self.thread.clone();
                self.open_research(ctx, async move {
                    let session = t3_server::athena::connect_research(workspace, &thread).await?;
                    let output = session.open(&receipt).await?;
                    Ok(tokio::task::spawn_blocking(move || Document::output(output)).await?)
                });
            }
            Event::Import(path)
                if path
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("athenashelf")) =>
            {
                let shelf = self.project_shelf()?;
                let (tx, rx) = mpsc::channel();
                self.tools.research.import = Some(rx);
                let ctx = ctx.clone();
                self.jobs.runtime.spawn_blocking(move || {
                    let _ = tx.send(shelf.import_archive(&path));
                    ctx.request_repaint();
                });
            }
            Event::Import(path) => {
                let shelf = if self.tools.research.in_shelf
                    || path
                        .extension()
                        .is_some_and(|v| v.eq_ignore_ascii_case("athenabook"))
                {
                    Some(self.project_shelf()?)
                } else {
                    None
                };
                self.open_research(ctx, async move {
                    tokio::task::spawn_blocking(move || {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .context("파일명을 읽을 수 없습니다.")?;
                        let data = views::read_file(&path, 65 * 1024 * 1024)?;
                        if let Some(shelf) = shelf {
                            let p = shelf.store(Paper::load(name, data)?)?;
                            Ok(Document::book(p))
                        } else {
                            Ok(Document::open(name, data))
                        }
                    })
                    .await?
                });
            }
            Event::Pin(kind, bytes, source) => {
                let (tx, rx) = mpsc::channel();
                self.tools.research.attachment = Some(rx);
                let workspace = self.jobs.workspace.clone();
                let thread = self.thread.clone();
                let ctx = ctx.clone();
                self.jobs.runtime.spawn(async move{
                    let pin=async{
                        let session=t3_server::athena::connect_research(workspace,&thread).await?;
                        let sha=views::digest(&bytes);
                        let r=match kind{
                            AttachmentType::Csv=>session.attach_csv(bytes,sha).await?,
                            AttachmentType::Step=>session.attach_step(bytes,sha).await?,
                        };
                        let reference=kind.reference(&r.sha256)?;
                        Ok(match kind{
                            AttachmentType::Csv=>format!("선택한 측정 자료의 결측치와 단위를 확인하고 전체 열을 분석해 줘.\n{source}\n{reference}"),
                            AttachmentType::Step=>format!("선택한 모델의 메시를 생성할 수 있는 공학 플러그인을 확인해 줘.\n{source}\n{reference}"),
                        })
                    };
                    let _=tx.send(pin.await);
                    ctx.request_repaint();
                });
            }
        };
        Ok(())
    }

    pub fn research_panel(&mut self, ui: &mut Ui) {
        if !self.research_enabled() && self.tools.research.file.is_none() {
            ui.weak("자료는 여기서 열 수 있습니다. 연구 도구를 실행하려면 로컬 Codex 또는 Claude 일반 대화를 선택하세요.");
        }
        let activity = if crate::app::rows(&self.detail, "runtimeRequests")
            .iter()
            .any(|r| r["status"] == "pending" && r["kind"] == "athena")
        {
            TurnActivity::AwaitingApproval
        } else if crate::app::rows(&self.detail, "runs").iter().any(|r| {
            r["completedAt"].is_null()
                && matches!(r["status"].as_str(), Some("running" | "waiting"))
        }) {
            TurnActivity::Running
        } else {
            TurnActivity::Idle
        };
        let result = self
            .tools
            .research
            .render(ui, activity)
            .and_then(|event| self.research_event(ui.ctx(), event));
        if let Err(error) = result {
            self.tools.research.error = Some(error.to_string());
        }
    }
}
