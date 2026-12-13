use crate::{
    app::{App, rows, s},
    jobs::Job,
    theme::*,
};
use egui::{Align, Context, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

#[cfg(any(test, feature = "athena-preview"))]
mod athena_preview;
pub(crate) mod browser;
pub(crate) mod device;
#[cfg(feature = "athena-preview")]
mod outputs_sheet;
mod terminal;
mod tool_diff;
pub(crate) use terminal::LoginTerminal;
mod git;
pub(crate) use git::RepositoryBook;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Panel {
    #[default]
    None,
    Files,
    Diff,
    Terminal,
    Side,
    Browser,
    Device,
    #[cfg(any(test, feature = "athena-preview"))]
    AthenaPreview,
    ToolDiff,
}

#[derive(Default)]
pub struct Tools {
    pub panel: Panel,
    recorded: tool_diff::Selection,
    #[cfg(any(test, feature = "athena-preview"))]
    athena_preview: athena_preview::Preview,
    #[cfg(feature = "athena-preview")]
    outputs_sheet: outputs_sheet::State,
    pub browser: browser::PanelState,
    pub device: device::PanelState,
    directory: String,
    files: Value,
    file: String,
    text: String,
    saved: String,
    saving: Option<String>,
    preview: bool,
    search: String,
    content_search: bool,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    focus_search: bool,
    line: Option<u64>,
    pub review: git::Review,
    diff: Value,
    pub terminals: terminal::Terminals,
    preview_revision: Option<String>,
}

impl Tools {
    // A single layout switch keeps panel width, header and message lane in step.
    pub(crate) fn inline_outputs(&self, ctx: &Context, maximized: bool) -> bool {
        #[cfg(feature = "athena-preview")]
        {
            self.panel == Panel::AthenaPreview && !maximized && ctx.content_rect().width() > 980.
        }
        #[cfg(not(feature = "athena-preview"))]
        {
            let _ = (ctx, maximized);
            false
        }
    }

    pub fn dirty(&self) -> bool {
        self.saved != self.text
    }
}

impl App {
    // Geometry is independent of who owns input. In particular a new
    // approval/secret or a higher priority window can suspend the modal
    // without collapsing the chat lane under an in-flight gesture.
    pub(crate) fn outputs_sheet_layout(&self, _ctx: &Context) -> bool {
        #[cfg(feature = "athena-preview")]
        {
            outputs_sheet::wants_sheet(
                self.tools.panel == Panel::AthenaPreview,
                self.commands.maximized,
                _ctx.content_rect().width(),
            )
        }
        #[cfg(not(feature = "athena-preview"))]
        {
            false
        }
    }

    pub fn toggle_panel(&mut self, panel: Panel) {
        if panel == self.tools.panel {
            self.tools.panel = Panel::None;
            return;
        }
        self.tools.panel = panel;
        if panel == Panel::Terminal {
            self.begin_terminal_visit(true);
        }
        if panel == Panel::Diff && self.begin_repository_restore() {
            return;
        }
        self.load_panel();
    }

    pub fn file_search(&mut self, content: bool) {
        if self.tools.dirty() {
            self.error = Some(
                crate::locale::tr(
                    "Save your edited file first.",
                    "편집 중인 파일을 먼저 저장해 주세요.",
                )
                .into(),
            );
            return;
        }
        self.tools.file.clear();
        self.tools.search.clear();
        self.tools.content_search = content;
        self.tools.focus_search = true;
        self.load_panel();
    }

    pub fn load_panel(&mut self) {
        if self.tools.panel == Panel::ToolDiff {
            return;
        }
        #[cfg(any(test, feature = "athena-preview"))]
        if self.tools.panel == Panel::AthenaPreview {
            self.tools.athena_preview = Default::default();
            return;
        }
        let cwd = self.cwd();
        if cwd.is_empty() {
            return;
        }
        match self.tools.panel {
            Panel::Files => {
                if self.tools.search.trim().is_empty() {
                    self.load(
                        Job::Files,
                        "projects.listEntries",
                        json!({"cwd":cwd,"directoryPath":self.tools.directory}),
                    );
                } else if self.tools.content_search {
                    self.load(Job::Files,"projects.searchContents",json!({"cwd":cwd,"query":self.tools.search,
                        "limit":300,"caseSensitive":self.tools.case_sensitive,"wholeWord":self.tools.whole_word,"useRegex":self.tools.regex}));
                } else {
                    self.load(
                        Job::Files,
                        "projects.searchEntries",
                        json!({"cwd":cwd,"query":self.tools.search,"limit":200}),
                    );
                }
            }
            Panel::Diff => self.load_review(),
            Panel::Terminal => {
                self.read_terminal();
            }
            Panel::Side => self.refresh_side(),
            Panel::Browser => self.load_browser(),
            Panel::Device => self.load_devices(),
            #[cfg(any(test, feature = "athena-preview"))]
            Panel::AthenaPreview => {}
            Panel::None | Panel::ToolDiff => {}
        }
    }

    pub fn receive_tools(&mut self, job: Job, data: Value) {
        match job {
            Job::BrowserList
            | Job::BrowserOpen
            | Job::BrowserClose
            | Job::BrowserProfiles
            | Job::BrowserServers
            | Job::BrowserStore => self.browser_response(job, data),
            Job::Files => self.tools.files = data,
            Job::Read => {
                self.tools.file = s(&data, "relativePath").to_owned();
                self.tools.text = s(&data, "contents").to_owned();
                self.tools.saved = self.tools.text.clone();
                self.tools.preview = data["truncated"] == true || data["lossy"] == true;
                self.tools.preview_revision = data["revision"].as_str().map(String::from);
            }
            Job::Save => {
                if let Some(saved) = self.tools.saving.take() {
                    self.tools.saved = saved;
                }
                self.tools.preview_revision = data["revision"].as_str().map(String::from);
                self.git_refresh();
            }
            Job::Diff => self.receive_diff(data),
            Job::PtyRead => self.terminal_received(data),
            Job::PtyOpen | Job::PtyClose | Job::PtyResize => self.read_terminal(),
            Job::PtyWrite => {}
            _ => self.receive_git(job, data),
        }
    }

    pub fn side_panel(&mut self, ctx: &Context) {
        if self.outputs_sheet_layout(ctx) {
            return;
        }
        let label = match self.tools.panel {
            Panel::Files => crate::locale::tr("Project files", "프로젝트 파일"),
            Panel::Diff => crate::locale::tr("Changes", "변경 사항"),
            Panel::ToolDiff => crate::locale::tr("Tool call", "도구 호출"),
            Panel::Terminal => crate::locale::tr("Terminal", "터미널"),
            Panel::Side => crate::locale::tr("Side chat", "사이드 채팅"),
            Panel::Browser => crate::locale::tr("Browser", "브라우저"),
            Panel::Device => crate::locale::tr("Devices", "기기"),
            #[cfg(any(test, feature = "athena-preview"))]
            Panel::AthenaPreview => athena_preview::title(),
            Panel::None => return,
        };
        // The fork's inline research panel leaves 360 points for the chat.
        // Do not let its remembered width override the editor or terminal.
        #[cfg(any(test, feature = "athena-preview"))]
        let outputs = self.tools.panel == Panel::AthenaPreview;
        #[cfg(not(any(test, feature = "athena-preview")))]
        let outputs = false;
        let max_width = if self.commands.maximized {
            ctx.available_rect().width() - 2.
        } else if outputs {
            (ctx.available_rect().width() - 360.)
                .min((ctx.content_rect().width() * 0.7).floor())
                .max(275.)
        } else {
            (ctx.available_rect().width() - 400.).max(275.)
        };
        let min_width = if self.commands.maximized {
            max_width
        } else if outputs {
            max_width.min(360.)
        } else if self.tools.panel == Panel::Device {
            max_width.min(320.)
        } else {
            275.
        };
        let inline = self.tools.inline_outputs(ctx, self.commands.maximized);
        egui::SidePanel::right(if outputs { "athena-outputs" } else { "tools" })
            .default_width(max_width.min(if outputs { 540. } else { 460. }))
            .width_range(min_width..=max_width)
            .resizable(true)
            .frame(
                Frame::new()
                    .fill(surface())
                    .stroke(Stroke::new(1_f32, border()))
                    .inner_margin(if inline {
                        Margin::symmetric(8, 8)
                    } else {
                        Margin::symmetric(15, 12)
                    }),
            )
            .show(ctx, |ui| {
                #[cfg(feature = "athena-preview")]
                if inline {
                    // The upper-right toggle and expand control live in the
                    // shared header. Don't add a second row above the tabs.
                    self.athena_preview(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).size(16.).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, Icon::Close, "", false)
                            .on_hover_text(crate::locale::tr("Close panel", "패널 닫기"))
                            .clicked()
                        {
                            self.close_side();
                            self.commands.previous_panel = self.tools.panel;
                            self.tools.panel = Panel::None;
                            self.commands.maximized = false;
                        }
                        if button(ui, Icon::Arrow, "", self.commands.maximized)
                            .on_hover_text(crate::locale::tr(
                                "Expand or restore panel",
                                "패널 확대 / 축소",
                            ))
                            .clicked()
                        {
                            self.commands.maximized = !self.commands.maximized;
                        }
                        if self.tools.panel != Panel::ToolDiff
                            && button(ui, Icon::Refresh, "", false)
                                .on_hover_text(crate::locale::tr("Refresh", "새로고침"))
                                .clicked()
                        {
                            self.load_panel();
                        }
                    });
                });
                ui.separator();
                match self.tools.panel {
                    Panel::Files => self.files(ui),
                    Panel::Diff => self.diff(ui),
                    Panel::ToolDiff => self.recorded_change_panel(ui),
                    Panel::Terminal => self.terminal(ui),
                    Panel::Side => self.side_chat(ui),
                    Panel::Browser => self.browser_panel(ui),
                    Panel::Device => self.device_panel(ui),
                    #[cfg(any(test, feature = "athena-preview"))]
                    Panel::AthenaPreview => self.athena_preview(ui),
                    Panel::None => {}
                }
            });
    }

    pub fn save_file(&mut self) {
        if self.tools.file.is_empty()
            || self.tools.preview
            || !self.tools.dirty()
            || self.jobs.busy(Job::Save)
        {
            return;
        }
        self.tools.saving = Some(self.tools.text.clone());
        self.load(
            Job::Save,
            "projects.writeFile",
            json!({"cwd":self.cwd(),"relativePath":self.tools.file,
            "contents":self.tools.text,"expectedRevision":self.tools.preview_revision}),
        );
    }

    fn files(&mut self, ui: &mut Ui) {
        if !self.tools.file.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if button(ui, Icon::Back, "", false).clicked() {
                    if self.tools.dirty() {
                        self.error = Some(
                            crate::locale::tr(
                                "Save or discard changes before returning to the file list.",
                                "저장하거나 변경을 취소한 뒤 파일 목록으로 돌아가세요.",
                            )
                            .into(),
                        );
                    } else {
                        self.tools.file.clear();
                        self.load_panel();
                    }
                }
                ui.label(RichText::new(&self.tools.file).size(13.).strong());
            });
            if self.tools.file.is_empty() {
                return;
            }
            ui.horizontal(|ui| {
                if self.tools.preview {
                    caption(
                        ui,
                        crate::locale::tr(
                            "This file is read-only.",
                            "이 파일은 미리보기만 가능합니다.",
                        ),
                    );
                } else if self.tools.dirty() {
                    let shortcut = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::S,
                    ));
                    if ui
                        .add_enabled(
                            !self.jobs.busy(Job::Save),
                            egui::Button::new(crate::locale::message!(
                                "Save   {shortcut}",
                                "저장   {shortcut}"
                            )),
                        )
                        .clicked()
                    {
                        self.save_file();
                    }
                    if ui
                        .add_enabled(
                            !self.jobs.busy(Job::Save),
                            egui::Button::new(crate::locale::tr("Discard changes", "변경 취소")),
                        )
                        .clicked()
                    {
                        self.tools.text = self.tools.saved.clone();
                    }
                } else {
                    chip(ui, crate::locale::tr("Saved", "저장됨"), success());
                }
                let lines = self.tools.text.lines().count();
                if lines == 1 {
                    caption(ui, crate::locale::tr("1 line", "1줄"));
                } else {
                    caption(ui, &crate::locale::message!("{lines} lines", "{lines}줄"));
                }
            });
            ui.separator();
            let mut scroll = egui::ScrollArea::both().auto_shrink([false, false]);
            if let Some(line) = self.tools.line.take() {
                scroll = scroll.vertical_scroll_offset(
                    (line.saturating_sub(4) as f32)
                        * ui.text_style_height(&egui::TextStyle::Monospace),
                );
            }
            scroll.show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.tools.text)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .interactive(!self.tools.preview)
                        .lock_focus(true)
                        .frame(false)
                        .code_editor(),
                );
            });
            return;
        }
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .selectable_value(
                    &mut self.tools.content_search,
                    false,
                    crate::locale::tr("File name", "파일 이름"),
                )
                .changed();
            changed |= ui
                .selectable_value(
                    &mut self.tools.content_search,
                    true,
                    crate::locale::tr("Content", "내용"),
                )
                .changed();
            if self.tools.content_search {
                changed |= ui
                    .toggle_value(&mut self.tools.case_sensitive, "Aa")
                    .on_hover_text(crate::locale::tr("Match case", "대소문자 구분"))
                    .changed();
                changed |= ui
                    .toggle_value(
                        &mut self.tools.whole_word,
                        crate::locale::tr("Whole word", "단어"),
                    )
                    .on_hover_text(crate::locale::tr("Match whole word", "단어 단위로 일치"))
                    .changed();
                changed |= ui
                    .toggle_value(&mut self.tools.regex, ".*")
                    .on_hover_text(crate::locale::tr("Use regular expression", "정규식 사용"))
                    .changed();
            }
        });
        let r = ui.add(
            egui::TextEdit::singleline(&mut self.tools.search)
                .hint_text(if self.tools.content_search {
                    crate::locale::tr("Search project contents…", "프로젝트 내용 검색…")
                } else {
                    crate::locale::tr("Search files", "파일 검색")
                })
                .desired_width(f32::INFINITY),
        );
        if self.tools.focus_search {
            r.request_focus();
            self.tools.focus_search = false;
        }
        if changed || r.changed() {
            self.load_panel();
        }
        if self.tools.content_search && !self.tools.search.is_empty() {
            let result = &self.tools.files;
            let matches = rows(result, "matches");
            caption(
                ui,
                &crate::locale::message!(
                    "Matching lines: {}{}",
                    "{}개의 일치하는 줄{}",
                    matches.len(),
                    if result["truncated"] == true {
                        crate::locale::tr(" (truncated)", " (일부 생략)")
                    } else {
                        ""
                    }
                ),
            );
            if result["regexFallbackError"].is_string() {
                caption(
                    ui,
                    crate::locale::tr(
                        "Invalid regular expression. Showing plain text matches instead.",
                        "정규식을 해석할 수 없어 일반 텍스트로 검색했습니다.",
                    ),
                );
            }
            let mut open = None;
            egui::ScrollArea::vertical().show(ui, |ui| {
                for hit in matches {
                    let path = s(hit, "path");
                    let line = hit["lineNumber"].as_u64().unwrap_or(1);
                    if ui
                        .selectable_label(false, format!("{path}  ·  {line}"))
                        .clicked()
                    {
                        open = Some((path.to_string(), line));
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(s(hit, "lineContent").trim())
                                .monospace()
                                .color(muted()),
                        )
                        .truncate(),
                    );
                }
            });
            if let Some((path, line)) = open {
                self.tools.line = Some(line);
                self.load(
                    Job::Read,
                    "projects.readFile",
                    json!({"cwd":self.cwd(),"relativePath":path}),
                );
            }
            return;
        }
        if !self.tools.directory.is_empty() {
            ui.horizontal(|ui| {
                if button(ui, Icon::Back, "", false)
                    .on_hover_text(crate::locale::tr("Parent folder", "상위 폴더"))
                    .clicked()
                {
                    self.tools.directory = Path::new(&self.tools.directory)
                        .parent()
                        .unwrap_or(Path::new(""))
                        .to_string_lossy()
                        .into_owned();
                    self.tools.search.clear();
                    self.load_panel();
                }
                caption(ui, &self.tools.directory);
            });
        }
        let entries = rows(&self.tools.files, "entries").to_vec();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.jobs.busy(Job::Files) {
                    ui.spinner();
                } else if entries.is_empty() {
                    caption(
                        ui,
                        if self.tools.search.trim().is_empty() {
                            crate::locale::tr("No files found.", "표시할 파일이 없습니다.")
                        } else {
                            crate::locale::tr("No matching files.", "일치하는 파일이 없습니다.")
                        },
                    );
                }
                ui.spacing_mut().item_spacing.y = 1.;
                for entry in &entries {
                    let path = s(entry, "path");
                    let name = if self.tools.search.is_empty() {
                        path.rsplit('/').next().unwrap_or(path)
                    } else {
                        path
                    };
                    let dir = entry["kind"] == "directory";
                    if row(
                        ui,
                        if dir { Icon::Folder } else { Icon::Files },
                        name,
                        false,
                    )
                    .on_hover_text(path)
                    .clicked()
                    {
                        if dir {
                            self.tools.directory = path.into();
                            self.tools.search.clear();
                            self.load_panel();
                        } else {
                            self.load(
                                Job::Read,
                                "projects.readFile",
                                json!({"cwd":self.cwd(),"relativePath":path}),
                            );
                        }
                    }
                }
            });
    }
}
