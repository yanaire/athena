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
mod file_caret;
mod file_copy;
#[cfg(test)]
mod file_editor_tests;
mod file_find;
mod file_gutter;
mod file_matches;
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
    file_listing: Option<file_matches::Listing>,
    file: String,
    file_owner: Option<FileScope>,
    opening: Option<FileRead>,
    text: String,
    saved: String,
    saving: Option<String>,
    preview: bool,
    reset_file_editor: bool,
    no_wrap: bool,
    toggle_wrap: bool,
    wrap_anchor: Option<egui::text::CCursor>,
    file_caret: file_caret::Follow,
    file_find: file_find::FileFind,
    file_copy: Option<file_copy::Button>,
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

// Jobs already rejects superseded serials of the same kind. Read and
// Save are independent, and the checkout can change without a switch.
struct FileScope {
    generation: u64,
    // Only Copy contents and the visible Files list consult this clock.
    access_at_read: u64,
    environment: String,
    project: String,
    cwd: String,
}

impl FileScope {
    fn current(&self, app: &App) -> bool {
        self.generation == app.generation
            && !self.environment.is_empty()
            && self.environment == s(&app.config["environment"], "environmentId")
            && !self.project.is_empty()
            && self.project == app.project
            && !self.cwd.is_empty()
            && self.cwd == app.cwd()
    }
}

struct FileRead {
    scope: FileScope,
    path: String,
    line: Option<u64>,
}

impl Tools {
    fn edit_file(&mut self, ui: &mut Ui, lines: usize) {
        // One live editor per Files pane. A new read, even of the same path,
        // must not inherit undo, IME or a pointer release from the previous view.
        let (slot, mut editor) = Self::file_editor_ids(ui);
        let fresh = std::mem::take(&mut self.reset_file_editor);
        if fresh {
            self.wrap_anchor = None;
            self.toggle_wrap = false;
            ui.memory_mut(|m| m.surrender_focus(editor));
            let next = slot.with(ui.ctx().cumulative_pass_nr());
            ui.data_mut(|d| {
                d.remove::<egui::text_edit::TextEditState>(editor);
                d.insert_temp(slot, next);
            });
            editor = next;
        }
        self.file_find.bar(ui, editor, &self.text);
        let anchor = self.wrap_anchor.take();
        let line = self.line.take();
        let h = ui.text_style_height(&egui::TextStyle::Monospace);
        const SCROLL: &str = "project-file-scroll";
        let jump =
            line.is_some() || anchor.is_some() || (!self.toggle_wrap && self.file_find.revealing());
        if jump || self.toggle_wrap {
            self.file_copy = None;
        }
        if jump {
            // A fixed offset alone does not cancel a previous cursor animation.
            let id = ui.make_persistent_id(egui::Id::new(SCROLL));
            egui::scroll_area::State::default().store(ui.ctx(), id);
        }
        let mut scroll = egui::ScrollArea::both()
            .id_salt(SCROLL)
            .auto_shrink([false, false])
            .animated(!jump);
        // Keep the previous best effort if a truncated preview does not
        // contain the requested row. Measured rows override this below.
        if let Some(line) = line {
            scroll = scroll.vertical_scroll_offset((line.saturating_sub(4) as f32) * h);
        }
        if fresh || !self.no_wrap {
            scroll = scroll.horizontal_scroll_offset(0.);
        }
        let mut margin = Margin::symmetric(4, 2);
        let available = ui.available_width() - ui.spacing().scroll.allocated_width();
        let gutter = file_gutter::reserve(ui, available, lines, &mut margin);
        let width = available - margin.sum().x;
        scroll.show_viewport(ui, |ui, viewport| {
            let mut no_wrap = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                let font = egui::TextStyle::Monospace.resolve(ui.style());
                let visuals = ui.visuals();
                let color = visuals
                    .override_text_color
                    .unwrap_or_else(|| visuals.widgets.inactive.text_color());
                ui.fonts_mut(|fonts| fonts.layout_no_wrap(text.as_str().to_owned(), font, color))
            };
            let mut editor = egui::TextEdit::multiline(&mut self.text)
                .id(editor)
                .font(egui::TextStyle::Monospace)
                .margin(margin)
                .desired_width(width)
                .interactive(!self.preview)
                .lock_focus(true)
                .frame(false)
                .code_editor();
            if self.no_wrap {
                editor = editor.layouter(&mut no_wrap);
            }
            // The gutter is fixed in screen space, including during horizontal scrolling.
            // Clip the editor's hit rect, text, selection and search mark together.
            let clip = ui.clip_rect();
            if let Some(column) = gutter {
                let mut body = clip;
                body.min.x = body.left().max(column.right());
                ui.set_clip_rect(body);
            }
            let edit = editor.show(ui);
            let follow =
                self.file_owner.is_some() && !(fresh || jump || self.toggle_wrap || self.preview);
            self.file_caret.observe(ui, &edit, viewport, follow);
            // Even Undo must not resurrect an invalidated pending read.
            if edit.response.changed() {
                self.file_copy = None;
                self.opening = None;
                self.file_find.edited();
            }
            // Search hits count hard line breaks, not soft wraps. Anchor a
            // reflow to a character in view, without retaining text or layout.
            let lead = (3. * h).min(viewport.height() * 0.4);
            let galley = &edit.galley;
            let hit = self
                .file_find
                .highlight(ui, &edit, !self.preview)
                .filter(|_| line.is_none() && anchor.is_none() && !self.toggle_wrap);
            if let Some(column) = gutter {
                ui.set_clip_rect(clip);
                file_gutter::paint(ui, &edit, column, viewport.height());
            }
            let target = line
                .and_then(|line| Self::line_origin(galley, line))
                .or_else(|| anchor.map(|cursor| galley.pos_from_cursor(cursor).min))
                .or(hit);
            if let Some(pos) = target {
                let x = if self.no_wrap {
                    (pos.x - viewport.width() * 0.1).max(0.)
                } else {
                    0.
                };
                // Preserve the existing reveal exactly if rounding leaves
                // the requested row within one line of its expected spot.
                let y = (pos.y - lead).max(0.);
                if anchor.is_some() || hit.is_some() || (viewport.top() - y).abs() >= h.min(lead) {
                    ui.scroll_with_delta(viewport.min.to_vec2() - vec2(x, y));
                }
            }
            if std::mem::take(&mut self.toggle_wrap) {
                let context = if viewport.top() > 0. { lead } else { 0. };
                let at = viewport.min.to_vec2() + vec2(0., context + h * 0.5);
                self.wrap_anchor = Some(galley.cursor_from_pos(at));
                self.no_wrap = !self.no_wrap;
                ui.ctx().request_repaint();
            }
        });
    }

    fn line_origin(galley: &egui::Galley, line: u64) -> Option<egui::Pos2> {
        let mut logical = 1;
        for row in &galley.rows {
            if logical == line {
                return Some(row.pos);
            }
            logical += u64::from(row.ends_with_newline);
        }
        None
    }

    fn file_editor_ids(ui: &Ui) -> (egui::Id, egui::Id) {
        let slot = ui.make_persistent_id("project-file-editor");
        (
            slot,
            ui.data(|d| d.get_temp::<egui::Id>(slot)).unwrap_or(slot),
        )
    }

    fn wrap_button(&mut self, ui: &mut Ui, editor: egui::Id) {
        let label = if self.no_wrap {
            crate::locale::tr("Enable word wrap", "자동 줄바꿈 켜기")
        } else {
            crate::locale::tr("Disable word wrap", "자동 줄바꿈 끄기")
        };
        file_find::reserve_action(ui, label);
        ui.push_id(("wrap", editor), |ui| {
            if ui
                .add_enabled(
                    !self.reset_file_editor,
                    egui::Button::new(label).selected(!self.no_wrap),
                )
                .clicked()
            {
                self.toggle_wrap = true;
            }
        });
    }

    fn leave_file(&mut self) {
        self.file_copy = None;
        self.file_find = Default::default();
        self.file.clear();
        self.file_owner = None;
        self.opening = None;
        self.saving = None;
        self.line = None;
    }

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
        self.tools.leave_file();
        self.tools.search.clear();
        self.tools.content_search = content;
        self.tools.focus_search = true;
        self.load_panel();
    }

    pub fn load_panel(&mut self) {
        self.tools.file_listing = None;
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
                // Capture access before submission; the serial is assigned by load.
                let access = self.jobs.provider_clock().1;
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
                        json!({"cwd":cwd,"query":self.tools.search,"limit":file_matches::LIMIT}),
                    );
                }
                self.tools.file_listing = Some(file_matches::Listing::pending(self, cwd, access));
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
            Job::Files => {
                self.tools.file_listing = self
                    .tools
                    .file_listing
                    .take()
                    .filter(|listing| listing.current(self))
                    .and_then(|listing| listing.complete(&data));
                self.tools.files = data;
            }
            Job::Read => {
                let Some(opening) = self.tools.opening.take() else {
                    return;
                };
                if self.tools.panel != Panel::Files
                    || !opening.scope.current(self)
                    || self.tools.dirty()
                    || self.tools.saving.is_some()
                {
                    return;
                }
                if opening.path != s(&data, "relativePath")
                    || !data["contents"].is_string()
                    || !data["lossy"].is_boolean()
                    || !data["truncated"].is_boolean()
                    || s(&data, "revision").trim().is_empty()
                {
                    self.error = Some(
                        crate::locale::tr(
                            "Could not verify the file read.",
                            "파일 읽기 결과를 확인할 수 없습니다.",
                        )
                        .into(),
                    );
                    return;
                }
                self.tools.file_find = Default::default();
                self.tools.reset_file_editor = true;
                self.tools.file_owner = Some(opening.scope);
                self.tools.line = opening.line;
                self.tools.file = opening.path;
                self.tools.text = s(&data, "contents").to_owned();
                self.tools.saved = self.tools.text.clone();
                self.tools.preview = data["truncated"] == true || data["lossy"] == true;
                self.tools.preview_revision = data["revision"].as_str().map(String::from);
            }
            Job::Save => {
                let Some(saved) = self.tools.saving.take() else {
                    return;
                };
                if !self.owns_file()
                    || Path::new(s(&data, "relativePath")) != Path::new(&self.tools.file)
                    || s(&data, "revision").trim().is_empty()
                {
                    self.error = Some(
                        crate::locale::tr(
                            "Could not verify the save. Your edits are still here.",
                            "저장 결과를 확인할 수 없습니다. 편집 내용은 그대로 유지했습니다.",
                        )
                        .into(),
                    );
                    return;
                }
                self.tools.saved = saved;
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
                let copy_editor = (self.tools.panel == Panel::Files && !self.tools.file.is_empty())
                    .then(|| Tools::file_editor_ids(ui).1);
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
                        if let Some(editor) = copy_editor {
                            self.file_copy_button(ui, editor, None);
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
        if !self.owns_file() {
            self.error = Some(
                crate::locale::tr(
                    "File location changed. Keep a copy of your edits and reopen the file.",
                    "파일 위치가 바뀌었습니다. 편집 내용을 따로 보관하고 파일을 다시 열어 주세요.",
                )
                .into(),
            );
            return;
        }
        self.tools.opening = None;
        self.tools.file_copy = None;
        self.tools.saving = Some(self.tools.text.clone());
        self.load(
            Job::Save,
            "projects.writeFile",
            json!({"cwd":self.cwd(),"relativePath":self.tools.file,
            "contents":self.tools.text,"expectedRevision":self.tools.preview_revision}),
        );
    }

    pub(crate) fn owns_file(&self) -> bool {
        self.tools
            .file_owner
            .as_ref()
            .is_some_and(|owner| owner.current(self))
    }

    pub(crate) fn read_panel_file(&mut self, path: &str, line: Option<u64>) {
        self.tools.line = line;
        self.load(
            Job::Read,
            "projects.readFile",
            json!({"cwd":self.cwd(),"relativePath":path}),
        );
    }

    pub(crate) fn begin_file_read(&mut self, input: &Value) {
        self.tools.file_copy = None;
        let line = self.tools.line.take();
        let path = s(input, "relativePath");
        self.tools.opening = (!path.is_empty()
            && self.tools.panel == Panel::Files
            && !self.tools.dirty()
            && self.tools.saving.is_none())
        .then(|| FileRead {
            scope: FileScope {
                generation: self.generation,
                access_at_read: self.jobs.provider_clock().1,
                environment: s(&self.config["environment"], "environmentId").to_owned(),
                project: self.project.clone(),
                cwd: s(input, "cwd").to_owned(),
            },
            path: path.to_owned(),
            line,
        });
    }

    pub(crate) fn finish_file_error(&mut self, job: Job) {
        match job {
            Job::Files => self.tools.file_listing = None,
            Job::Read => self.tools.opening = None,
            Job::Save => self.tools.saving = None,
            _ => {}
        }
    }

    pub(crate) fn observe_file_scope(&mut self) {
        if self
            .tools
            .file_listing
            .as_ref()
            .is_some_and(|listing| !listing.current(self))
        {
            self.tools.file_listing = None;
        }
        if self
            .tools
            .opening
            .as_ref()
            .is_some_and(|read| !read.scope.current(self))
        {
            self.tools.opening = None;
        }
        if !self.owns_file() {
            self.tools.file_find = Default::default();
            self.tools.file_owner = None;
            self.tools.saving = None;
        }
    }

    pub(crate) fn end_file_frame(&mut self) {
        self.finish_file_copy();
        if self.tools.panel != Panel::Files || !self.tools.file.is_empty() {
            self.tools.file_listing = None;
        }
        self.tools
            .file_find
            .finish(self.tools.panel == Panel::Files);
        if self.tools.panel != Panel::Files {
            self.tools.file_copy = None;
            self.tools.opening = None;
        }
    }

    fn files(&mut self, ui: &mut Ui) {
        if !self.tools.file.is_empty() {
            let (_, editor) = Tools::file_editor_ids(ui);
            ui.horizontal_wrapped(|ui| {
                let back = button(ui, Icon::Back, "", false);
                if back.clicked() {
                    if self.tools.dirty() {
                        self.error = Some(
                            crate::locale::tr(
                                "Save or discard changes before returning to the file list.",
                                "저장하거나 변경을 취소한 뒤 파일 목록으로 돌아가세요.",
                            )
                            .into(),
                        );
                    } else {
                        self.tools.leave_file();
                        self.load_panel();
                    }
                }
                let name = ui.label(RichText::new(&self.tools.file).size(13.).strong());
                // If the title bar is too narrow, use only existing whitespace
                // in the file row. Never reflow the title or the edit controls.
                let mut gap = back.rect;
                gap.min.x = name.rect.right().max(gap.right()) + ui.spacing().item_spacing.x;
                gap.max.x = ui.max_rect().right().min(ui.clip_rect().right());
                self.file_copy_button(ui, editor, Some(gap));
            });
            if self.tools.file.is_empty() {
                return;
            }
            let controls = ui.horizontal_wrapped(|ui| {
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
                        self.tools.opening = None;
                        self.tools.file_copy = None;
                        self.tools.text = self.tools.saved.clone();
                        self.tools.file_find.edited();
                    }
                } else {
                    chip(ui, crate::locale::tr("Saved", "저장됨"), success());
                }
                // The empty document and the editable row after a final LF both count.
                let lines = self.tools.text.split('\n').count();
                if lines == 1 {
                    caption(ui, crate::locale::tr("1 line", "1줄"));
                } else {
                    caption(ui, &crate::locale::message!("{lines} lines", "{lines}줄"));
                }
                self.tools.wrap_button(ui, editor);
                if self.tools.file_owner.is_some() {
                    self.tools
                        .file_find
                        .button(ui, editor, self.tools.reset_file_editor);
                }
                lines
            });
            ui.separator();
            self.tools.edit_file(ui, controls.inner);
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
            let visit = self.file_row_visit(ui);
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
                file_matches::show(ui, visit, |ui| {
                    for hit in matches {
                        let path = s(hit, "path");
                        let line = hit["lineNumber"].as_u64().unwrap_or(1);
                        let row = ui.selectable_label(false, format!("{path}  ·  {line}"));
                        if file_matches::chosen(row)
                            && !path.is_empty()
                            && hit["lineNumber"].as_u64().is_some_and(|n| n > 0)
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
            });
            if let Some((path, line)) = open
                && self.owns_file_rows()
            {
                self.read_panel_file(&path, Some(line));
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
        let visit = self.file_row_visit(ui);
        let entries = rows(&self.tools.files, "entries");
        let mut open = None;
        let note = self
            .tools
            .file_listing
            .as_ref()
            .and_then(|listing| listing.footer(self, ui));
        // ScrollArea extends the clip of the final interactive row past its viewport.
        let gap = ui.visuals().clip_rect_margin + 1.;
        let height = note.as_ref().map_or(f32::INFINITY, |note| {
            ui.available_height() - note.size().y - ui.spacing().item_spacing.y - gap
        });
        egui::ScrollArea::vertical()
            .max_height(height)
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
                file_matches::show(ui, visit, |ui| {
                    for entry in entries {
                        let path = s(entry, "path");
                        let name = if self.tools.search.is_empty() {
                            path.rsplit('/').next().unwrap_or(path)
                        } else {
                            path
                        };
                        let dir = entry["kind"] == "directory";
                        let row = row(
                            ui,
                            if dir { Icon::Folder } else { Icon::Files },
                            name,
                            false,
                        )
                        .on_hover_text(path);
                        if file_matches::chosen(row) && file_matches::valid_entry(entry) {
                            open = Some((path.to_owned(), dir));
                        }
                    }
                });
            });
        if let Some((path, dir)) = open
            && self.owns_file_rows()
        {
            if dir {
                self.tools.directory = path;
                self.tools.search.clear();
                self.load_panel();
            } else {
                self.read_panel_file(&path, None);
            }
        }
        if let Some(note) = note
            && !self.jobs.busy(Job::Files)
        {
            ui.add_space(gap);
            ui.add(egui::Label::new(note).selectable(false));
        }
    }
}
