//! Commands share entry points between menus, keyboard bindings and search.
use crate::{
    app::{App, rows, s},
    jobs::Job,
    locale::tr,
    panels::Panel,
    theme::*,
};
use egui::{Context, Key, Modifiers, RichText, Ui};
use serde_json::{Value, json};

mod keyboard;
mod picker;
pub(crate) use keyboard::{composer_id, insert_suggestion, take_send, take_suggestion};

const COMMANDS: &[(&str, &str, &str)] = &[
    ("chat.new", "New thread", "새 대화"),
    (
        "chat.newLocal",
        "New thread in a local folder",
        "로컬 폴더에서 새 대화",
    ),
    (
        "chat.newWithoutProject",
        "New thread without a project",
        "프로젝트 없이 시작",
    ),
    ("project.open", "Open project folder", "프로젝트 폴더 열기"),
    (
        "project.settings",
        "Project settings",
        "프로젝트 설정 · 스크립트",
    ),
    (
        "projectSearch.toggle",
        "Search project contents",
        "프로젝트 내용 검색",
    ),
    ("chat.find", "Find in current thread", "현재 대화에서 찾기"),
    ("filePicker.toggle", "Go to file", "파일 검색"),
    ("file.save", "Save current file", "편집 중인 파일 저장"),
    (
        "editor.openFavorite",
        "Open in external editor",
        "외부 편집기로 열기",
    ),
    (
        "modelPicker.toggle",
        "Choose provider and model",
        "제공자 및 모델 선택",
    ),
    ("composer.dictation", "Dictate a message", "음성 받아쓰기"),
    (
        "voice.settings",
        "Voice and read-aloud settings",
        "음성 입력과 읽어주기 설정",
    ),
    ("composer.mode", "Toggle plan mode", "계획 모드 전환"),
    (
        "composer.workspace",
        "Choose workspace and branch",
        "작업 폴더와 브랜치 선택",
    ),
    (
        "composer.stash",
        "Stash or restore draft",
        "작성 중인 메시지 보관 / 복원",
    ),
    ("thread.stop", "Stop current task", "현재 작업 중지"),
    ("thread.pin", "Pin or unpin thread", "대화 고정 / 해제"),
    (
        "thread.settle",
        "Settle or reopen thread",
        "대화 정리 / 다시 활성화",
    ),
    (
        "thread.archive",
        "Archive or restore thread",
        "대화 보관 / 복원",
    ),
    (
        "thread.copyReference",
        "Copy thread reference",
        "대화 참조 복사",
    ),
    ("thread.next", "Next thread", "다음 대화"),
    ("thread.previous", "Previous thread", "이전 대화"),
    ("navigation.back", "Go back", "이전 위치로"),
    ("navigation.forward", "Go forward", "다음 위치로"),
    (
        "device.toggle",
        "Toggle device panel",
        "기기 패널 열기 / 닫기",
    ),
    (
        "device.settings",
        "Device connection settings",
        "기기 연결 설정",
    ),
    ("preview.toggle", "Toggle browser", "브라우저 열기 / 닫기"),
    ("preview.refresh", "Reload page", "페이지 새로고침"),
    ("preview.focusUrl", "Focus address bar", "주소창으로 이동"),
    ("preview.find", "Find on page in browser", "페이지에서 찾기"),
    ("preview.zoomIn", "Zoom in", "페이지 확대"),
    ("preview.zoomOut", "Zoom out", "페이지 축소"),
    ("preview.resetZoom", "Reset zoom", "기본 배율"),
    ("terminal.toggle", "Toggle terminal", "터미널 열기 / 닫기"),
    ("terminal.new", "New terminal", "새 터미널"),
    ("terminal.close", "Close terminal", "터미널 종료"),
    (
        "terminal.split",
        "Split terminal left and right",
        "터미널 좌우 분할",
    ),
    (
        "terminal.splitVertical",
        "Split terminal top and bottom",
        "터미널 상하 분할",
    ),
    ("terminal.previous", "Previous terminal", "이전 터미널"),
    ("terminal.next", "Next terminal", "다음 터미널"),
    ("diff.toggle", "Show changes", "변경 사항 보기"),
    (
        "git.actions",
        "Commit, push, or create a PR",
        "커밋 · 푸시 · PR 생성",
    ),
    (
        "git.branches",
        "Switch or create a branch",
        "브랜치 전환 및 생성",
    ),
    ("sidebar.toggle", "Toggle sidebar", "사이드바 전환"),
    ("rightPanel.toggle", "Toggle right panel", "작업 패널 전환"),
    (
        "rightPanel.toggleMaximized",
        "Maximize or restore right panel",
        "작업 패널 확대 / 축소",
    ),
    ("theme.select", "Theme and fonts", "테마와 글꼴"),
    ("appearance.cycle", "Cycle appearance", "화면 모드 변경"),
    ("providers.open", "Provider settings", "제공자 설정"),
    ("issues.open", "Open issues", "이슈 보기"),
    (
        "pullRequests.open",
        "Open pull requests",
        "풀 리퀘스트 보기",
    ),
    (
        "repository.open",
        "Clone or publish repository",
        "저장소 복제 및 게시",
    ),
    ("usage.open", "Open usage", "토큰 및 비용 사용량"),
    ("keybindings.open", "Keyboard shortcuts", "키보드 단축키"),
    ("settings.open", "Open settings", "설정"),
    (
        "connections.open",
        "Manage devices and permissions",
        "기기 연결 및 권한 관리",
    ),
    (
        "scheduledTasks.open",
        "Scheduled tasks and webhooks",
        "예약 작업과 웹훅",
    ),
    ("workflows.open", "Open workflows", "워크플로 열기"),
    ("diagnostics.open", "System information", "시스템 정보"),
];

// Keep action IDs and source order stable across language changes. Only the
// built-in name is localized; a user's project or thread title stays literal.
fn palette_commands(query: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let query = query.trim().to_lowercase();
    COMMANDS.iter().filter_map(move |&(id, en, ko)| {
        let matches = query.is_empty()
            || [id, en, ko]
                .iter()
                .any(|s| s.to_lowercase().contains(&query));
        matches.then(|| (id, tr(en, ko)))
    })
}

fn binding_title<'a>(id: &'a str, keys: &str, query: &str) -> Option<&'a str> {
    let (en, ko) = COMMANDS
        .iter()
        .find(|&&(cmd, _, _)| id == cmd)
        .map(|&(_, en, ko)| (en, ko))
        .unwrap_or((id, id));
    // Preserve searches spanning the command name, stable ID and key chord.
    (query.is_empty()
        || [en, ko].iter().any(|title| {
            format!("{title} {id} {keys}")
                .to_lowercase()
                .contains(query)
        }))
    .then(|| tr(en, ko))
}

#[derive(Default)]
pub struct Commands {
    pub palette: bool,
    pub(crate) picker: picker::Picker,
    pub composer_focus: bool,
    pub recall: keyboard::Recall,
    ime_owner: Option<egui::Id>,
    pub search_focus: bool,
    pub find: bool,
    pub find_query: String,
    pub find_index: usize,
    pub scroll_to: Option<String>,
    pub back: Vec<(String, String)>,
    pub forward: Vec<(String, String)>,
    pub history_move: bool,
    pub force_local: bool,
    pub maximized: bool,
    pub previous_panel: Panel,
    pub after_send: Option<String>,
    query: String,
    cursor: usize,
    auto_focus: bool,
}

fn key_id(key: Key) -> String {
    match key {
        Key::ArrowLeft => "arrowleft".into(),
        Key::ArrowRight => "arrowright".into(),
        Key::ArrowUp => "arrowup".into(),
        Key::ArrowDown => "arrowdown".into(),
        Key::Space => " ".into(),
        Key::Escape => "escape".into(),
        Key::Enter => "enter".into(),
        k => k.symbol_or_name().to_lowercase(),
    }
}
fn fits(binding: &Value, key: &str, m: Modifiers, requires_modifier: bool) -> bool {
    let rule = &binding["shortcut"];
    let platform = rule["modKey"] == true;
    // Match v0.1.15 resolveShortcutForComposerModifier without editing persisted bindings.
    // Mod+Enter becomes primary send, so only the three plain secondary chords move.
    let shifted_send = requires_modifier
        && key == "enter"
        && platform
        && rule["ctrlKey"] != true
        && rule["metaKey"] != true
        && rule["altKey"] != true
        && matches!(
            s(binding, "command"),
            "composer.sendAlternate" | "composer.sendBackground" | "composer.sendAndNextThread"
        );
    let mac = cfg!(target_os = "macos");
    rule["key"] == key
        && m.ctrl == (rule["ctrlKey"] == true || (!mac && platform))
        && m.mac_cmd == (rule["metaKey"] == true || (mac && platform))
        && m.alt == (rule["altKey"] == true)
        && m.shift == (rule["shiftKey"] == true || shifted_send)
}

pub fn label(rule: &Value) -> String {
    let b = &rule["shortcut"];
    let mut segments = Vec::new();
    for (field, name) in [
        (
            "modKey",
            if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl"
            },
        ),
        ("metaKey", "Cmd"),
        ("ctrlKey", "Ctrl"),
        ("altKey", "Alt"),
        ("shiftKey", "Shift"),
    ] {
        if b[field] == true {
            segments.push(name.to_string());
        }
    }
    let key = s(b, "key");
    segments.push(if key == " " {
        "Space".into()
    } else {
        key.to_uppercase()
    });
    segments.join(" + ")
}

impl App {
    fn shortcut_when(&self, v: &Value, editing: bool) -> bool {
        if v.is_null() {
            return true;
        }
        match s(v, "type") {
            "and" => {
                self.shortcut_when(&v["left"], editing) && self.shortcut_when(&v["right"], editing)
            }
            "or" => {
                self.shortcut_when(&v["left"], editing) || self.shortcut_when(&v["right"], editing)
            }
            "not" => !self.shortcut_when(&v["node"], editing),
            "identifier" => match s(v, "name") {
                "previewFocus" => self.tools.panel == Panel::Browser && self.tools.browser.focused,
                "terminalFocus" => {
                    self.tools.panel == Panel::Terminal && self.tools.terminals.focused
                }
                "isDesktop" => true,
                "isMac" => cfg!(target_os = "macos"),
                "editableFocus" => editing,
                "rightPanelOpen" => self.tools.panel != Panel::None,
                "usagePageOpen" => self.settings.visible && self.settings.tab == 6,
                "modelPickerOpen" => self.commands.picker.open(),
                "composerFocus" => self.commands.composer_focus,
                "composerEmpty" => self.draft.text.is_empty(),
                "draftThreadRoute" => rows(&self.detail, "runs").is_empty(),
                "turnRunning" => rows(&self.detail, "runs")
                    .iter()
                    .any(|r| r["completedAt"].is_null()),
                _ => false,
            },
            _ => false,
        }
    }

    pub fn shortcuts(&mut self, ctx: &Context) {
        if self.commands.begin_keyboard_frame(ctx, &self.thread) {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.open_settings(0);
            return;
        }
        if self.settings.visible || self.rename.is_some() {
            return;
        }
        if self.commands.palette || self.commands.picker.open() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                // Closing the picker must not also dismiss the composer hint.
                ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                self.commands.palette = false;
                self.commands.picker.close();
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
            self.pick_folder();
            return;
        }
        // The focused editor owns Mod+S. A modified but unfocused file must
        // not steal a composer stash, nor should a clean file stash the chat.
        if !self.commands.composer_focus
            && self.tools.dirty()
            && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S))
        {
            self.save_file();
            return;
        }
        let events = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        repeat,
                        ..
                    } => Some((*key, *modifiers, *repeat)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        if events.is_empty() {
            return;
        }
        let editable = ctx.wants_keyboard_input();
        let requires_modifier = self.commands.composer_focus
            && self
                .settings
                .prefs
                .send_shortcut
                .requires_modifier(&self.draft.text);
        for (key, mods, repeat) in events {
            let id = key_id(key);
            let command = rows(&self.config, "keybindings")
                .iter()
                .rev()
                .find(|b| {
                    fits(b, &id, mods, requires_modifier)
                        && self.shortcut_when(&b["whenAst"], editable)
                })
                .map(|b| s(b, "command").to_owned());
            if command.as_deref() == Some("composer.stash")
                && (!self.commands.composer_focus || repeat)
            {
                continue;
            }
            if repeat
                && command
                    .as_deref()
                    .is_some_and(|c| c.starts_with("composer.send"))
            {
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if command.as_deref() == Some("composer.dictation") {
                if !repeat {
                    self.shortcut_voice(ctx, Some(key));
                }
                ctx.input_mut(|i| {
                    i.consume_key(mods, key);
                });
                continue;
            }
            if let Some(command) = command
                && self.perform(ctx, &command)
            {
                ctx.input_mut(|i| {
                    i.consume_key(mods, key);
                });
            }
        }
    }

    pub fn show_palette(&mut self) {
        self.commands.palette = true;
        self.commands.picker.close();
        self.commands.cursor = 0;
        self.commands.query.clear();
        self.commands.auto_focus = true;
    }

    fn history(&mut self, back: bool) {
        if self.tools.dirty() {
            return;
        }
        let c = &mut self.commands;
        if let Some((pid, tid)) = if back { c.back.pop() } else { c.forward.pop() } {
            let other = if back { &mut c.forward } else { &mut c.back };
            other.push((self.project.clone(), self.thread.clone()));
            c.history_move = true;
            self.switch(pid, tid);
            self.commands.history_move = false;
        }
    }

    pub fn step_thread(&mut self, delta: isize, jump: Option<usize>) {
        let threads = rows(&self.shell, "threads");
        if threads.is_empty() {
            return;
        }
        let i = threads
            .iter()
            .position(|t| t["id"] == self.thread)
            .unwrap_or(0);
        let next = jump
            .unwrap_or_else(|| (i as isize + delta).rem_euclid(threads.len() as isize) as usize);
        if let Some(t) = threads.get(next) {
            self.switch(s(t, "projectId").to_owned(), s(t, "id").to_owned());
        }
    }

    pub fn perform(&mut self, ctx: &Context, cmd: &str) -> bool {
        match cmd{
            "commandPalette.toggle"=>self.show_palette(),
            "chat.new"|"chat.newLocal"=>{
                self.commands.force_local=cmd=="chat.newLocal";
                self.create(self.project.clone());
            }
            "chat.newWithoutProject"=>self.new_scratch(),
            "issues.open"=>self.open_forge(crate::forge::Page::Issues),
            "pullRequests.open"=>self.open_forge(crate::forge::Page::Pulls),
            "repository.open"=>self.open_forge(crate::forge::Page::Source),
            "pullRequest.copyNumber" if self.forge.open()=>self.copy_pr_number(ctx),
            "project.open"=>self.pick_folder(),
            "file.save"=>self.save_file(),
            "editor.openFavorite"=>self.open_editor(),
            "sidebar.toggle"=>self.hidden= !self.hidden,
            "settings.open"=>self.open_settings(0),
            "connections.open"=>self.open_settings(10),
            "project.settings"=>self.open_settings(1),
            "providers.open"=>self.open_settings(2),
            "keybindings.open"=>self.open_settings(3),
            "theme.select"|"themeEditor.toggle"=>self.open_settings(4),
            "usage.open"=>self.open_settings(6),
            "scheduledTasks.open"=>self.open_settings(7),
            "workflows.open"=>self.open_settings(8),
            "diagnostics.open"=>self.open_settings(5),
            "appearance.cycle"=>self.settings.prefs.theme=if ctx.theme()==egui::Theme::Dark{"light"}else{"dark"}.into(),
            "chat.find"=>{self.commands.find= !self.commands.find;self.commands.auto_focus=true;}
            "projectSearch.toggle"|"filePicker.toggle"=>{
                self.tools.panel=Panel::Files;
                self.file_search(cmd=="projectSearch.toggle");
            }
            "navigation.back" if self.forge.open()=>self.forge_back(),
            "navigation.back"=>self.history(true),
            "navigation.forward"=>self.history(false),
            "workspace.focusNext"|"workspace.focusPrevious"=>{
                if self.commands.composer_focus{self.commands.search_focus=true;self.hidden=false;}
                else{self.focus=true;}
            }
            "rightPanel.toggle"|"rightPanel.close"|"view.reopenClosed"|"rightPanel.new"|"threadPanel.toggle"=>{
                if self.tools.panel!=Panel::None && matches!(cmd,"rightPanel.toggle"|"rightPanel.close"){
                    self.commands.previous_panel=self.tools.panel;
                    self.tools.panel=Panel::None;
                }else if cmd!="rightPanel.close"{
                    let previous=self.commands.previous_panel;
                    self.tools.panel=if previous==Panel::None||cmd=="rightPanel.new"{Panel::Files}else{previous};
                    self.load_panel();
                }
            }
            "rightPanel.toggleMaximized"=>self.commands.maximized= !self.commands.maximized,
            "device.toggle"=>self.toggle_panel(Panel::Device),
            "device.settings"=>self.open_settings(11),
            "voice.settings"=>self.open_settings(12),
            "composer.dictation"=>self.shortcut_voice(ctx,None),
            "preview.toggle"=>self.toggle_panel(Panel::Browser),
            _ if cmd.starts_with("preview.")=>self.browser_command(cmd),
            "terminal.toggle"=>self.toggle_panel(Panel::Terminal),
            "terminal.new"=>self.new_terminal(None,None),
            "terminal.close"=>self.close_terminal(),
            "terminal.split"|"terminal.splitVertical"=>self.new_terminal(Some(cmd=="terminal.split"),None),
            "terminal.previous"=>self.terminal_cycle(-1),
            "terminal.next"=>self.terminal_cycle(1),
            "diff.toggle"=>self.toggle_panel(Panel::Diff),
            "git.actions"=>self.open_commit(),
            "composer.branch"|"composer.workspace"|"git.branches"|"composer.previousWorktree"=>self.show_branches(),
            "modelPicker.toggle"|"composer.host"=>self.open_models(),
            "composer.mode"=>{
                self.plan= !self.plan;
                self.command(Job::Mutate,json!({"type":"thread.interaction-mode.set","interactionMode":if self.plan{"plan"}else{"default"}}));
            }
            "composer.stash"=>self.stash(),
            "composer.sendAndNewThread"|"composer.sendAndNextThread"|"composer.sendBackground"|"composer.sendAlternate"=>{
                if !self.commands.composer_focus || !self.can_send_draft(){return false;}
                let running=rows(&self.detail,"runs").iter().any(|r|r["completedAt"].is_null());
                self.send_message(running);
                if self.sending.is_some(){self.commands.after_send=Some(cmd.to_owned());}
            }
            "thread.next"=>self.step_thread(1,None),
            "thread.previous"=>self.step_thread(-1,None),
            "thread.stop"=>self.command(Job::Mutate,json!({"type":"thread.stop"})),
            "thread.pin"=>self.command(Job::Mutate,json!({"type":if self.detail["thread"]["pinnedAt"].is_string(){"thread.unpin"}else{"thread.pin"}})),
            "thread.archive"=>self.command(Job::Mutate,json!({"type":if self.detail["thread"]["archivedAt"].is_string(){"thread.unarchive"}else{"thread.archive"}})),
            "thread.settle"=>self.command(Job::Mutate,json!({"type":if self.detail["thread"]["settledAt"].is_string(){"thread.unsettle"}else{"thread.settle"}})),
            "thread.copyReference"=>ctx.copy_text(format!("t3code://thread/{}/{}",s(&self.config["environment"],"environmentId"),self.thread)),
            other if other.starts_with("thread.jump.")=>{
                if let Ok(idx)=other[12..].parse::<usize>(){self.step_thread(0,Some(idx.saturating_sub(1)));}
            }
            _=>return false,
        }
        true
    }

    pub fn command_windows(&mut self, ctx: &Context) {
        if self.commands.picker.open() {
            self.model_window(ctx);
        }
        if self.commands.palette {
            let mut selected = None;
            let modal = egui::Modal::new(egui::Id::new("command-palette")).show(ctx, |ui| {
                ui.set_width(515_f32.min(ctx.content_rect().width() - 100.));
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.commands.query)
                        .desired_width(f32::INFINITY)
                        .hint_text(tr(
                            "Search commands, projects, and threads...",
                            "명령, 대화, 프로젝트 검색",
                        )),
                );
                if self.commands.auto_focus {
                    field.request_focus();
                    self.commands.auto_focus = false;
                }
                if field.changed() {
                    self.commands.cursor = 0;
                }
                let query = self.commands.query.trim().to_lowercase();
                let mut entries: Vec<(String, String, String)> = Vec::new();
                for (cmd, title) in palette_commands(&self.commands.query) {
                    let shortcut = rows(&self.config, "keybindings")
                        .iter()
                        .rev()
                        .find(|r| r["command"] == cmd)
                        .map(label)
                        .unwrap_or_default();
                    entries.push((cmd.into(), title.into(), shortcut));
                }
                for thread in rows(&self.shell, "threads") {
                    let project = rows(&self.shell, "projects")
                        .iter()
                        .find(|p| p["id"] == thread["projectId"])
                        .map(|p| s(p, "title"))
                        .unwrap_or_default();
                    let title = format!("{project}   /   {}", s(thread, "title"));
                    if title.to_lowercase().contains(&query) {
                        entries.push((
                            format!("open:{}", s(thread, "projectId")),
                            title,
                            s(thread, "id").into(),
                        ));
                    }
                }
                if entries.is_empty() {
                    caption(
                        ui,
                        tr(
                            "No matching commands, projects, or threads.",
                            "일치하는 항목이 없습니다.",
                        ),
                    );
                    return;
                }
                let cursor = &mut self.commands.cursor;
                let previous = *cursor;
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                    *cursor = (*cursor + 1) % entries.len();
                }
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                    *cursor = (*cursor + entries.len() - 1) % entries.len();
                }
                *cursor = (*cursor).min(entries.len() - 1);
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                egui::ScrollArea::vertical()
                    .max_height(370.)
                    .show(ui, |ui| {
                        for (i, (cmd, title, extra)) in entries.iter().enumerate() {
                            let text = if extra.is_empty() || cmd.starts_with("open:") {
                                title.clone()
                            } else {
                                format!("{title}      {extra}")
                            };
                            let response = row(
                                ui,
                                if cmd.starts_with("open:") {
                                    Icon::Chat
                                } else {
                                    Icon::Arrow
                                },
                                &text,
                                *cursor == i,
                            );
                            if *cursor == i && previous != *cursor {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() || (*cursor == i && enter) {
                                selected = Some((cmd.clone(), extra.clone()));
                            }
                        }
                    });
            });
            if modal.should_close() || selected.is_some() {
                self.commands.palette = false;
            }
            if let Some((command, extra)) = selected {
                if let Some(id) = command.strip_prefix("open:") {
                    self.switch(id.to_owned(), extra);
                } else {
                    self.perform(ctx, &command);
                }
            }
        }
        if self.commands.find {
            let mut visible = true;
            egui::Window::new(tr("Find in thread", "대화에서 찾기"))
                // Keep the original window ID and editor focus across language changes.
                .id(egui::Id::new("대화에서 찾기"))
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-20., 66.))
                .open(&mut visible)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    let state = &mut self.commands;
                    ui.horizontal(|ui| {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut state.find_query)
                                .hint_text(tr("Search text", "검색어")),
                        );
                        if state.auto_focus {
                            field.request_focus();
                            state.auto_focus = false;
                        }
                        if field.changed() {
                            state.find_index = 0;
                        }
                        let query = state.find_query.to_lowercase();
                        let items = rows(&self.detail, "turnItems")
                            .iter()
                            .filter(|t| {
                                !query.is_empty() && s(t, "text").to_lowercase().contains(&query)
                            })
                            .collect::<Vec<_>>();
                        if items.is_empty() {
                            caption(ui, "0 / 0");
                            return;
                        }
                        let mut navigate = field.changed();
                        if ui.small_button(tr("Previous", "이전")).clicked() {
                            state.find_index = (state.find_index + items.len() - 1) % items.len();
                            navigate = true;
                        }
                        if ui.small_button(tr("Next", "다음")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter))
                        {
                            state.find_index = (state.find_index + 1) % items.len();
                            navigate = true;
                            field.request_focus();
                        }
                        state.find_index = state.find_index.min(items.len() - 1);
                        caption(ui, &format!("{} / {}", state.find_index + 1, items.len()));
                        if navigate {
                            state.scroll_to = Some(s(items[state.find_index], "id").into());
                        }
                    });
                });
            if !visible || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.commands.find = false;
            }
        }
    }

    pub fn shortcut_settings(&mut self, ui: &mut Ui) {
        crate::settings::heading(ui, tr("Custom shortcuts", "사용자 단축키"));
        for issue in rows(&self.config, "issues") {
            ui.colored_label(error_color(), s(issue, "message"));
        }
        for binding in rows(&self.settings.custom, "bindings").to_vec() {
            ui.horizontal_wrapped(|ui| {
                ui.monospace(s(&binding, "key"));
                ui.label(s(&binding, "command"));
                caption(ui, s(&binding, "when"));
                if ui.small_button(tr("Remove", "삭제")).clicked() {
                    self.load(Job::Bindings, "server.removeKeybinding", binding.clone());
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            let st = &mut self.settings;
            egui::ComboBox::from_id_salt("command-choice")
                .selected_text(if st.command.is_empty() {
                    tr("Choose command", "명령 선택")
                } else {
                    &st.command
                })
                .show_ui(ui, |ui| {
                    for &(cmd, en, ko) in COMMANDS {
                        ui.selectable_value(&mut st.command, cmd.to_string(), tr(en, ko));
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut st.key)
                    .desired_width(130.)
                    .hint_text("mod+shift+k"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut st.condition)
                    .desired_width(154.)
                    .hint_text(tr("Condition (optional)", "조건 (선택 사항)")),
            );
            if ui
                .add_enabled(
                    !st.command.is_empty() && !st.key.trim().is_empty(),
                    egui::Button::new(tr("Save", "저장")),
                )
                .clicked()
            {
                let mut input = json!({"key":st.key,"command":st.command});
                if !st.condition.trim().is_empty() {
                    input["when"] = json!(st.condition.trim());
                }
                self.load(Job::Bindings, "server.upsertKeybinding", input);
            }
        });
        caption(
            ui,
            tr(
                "Use mod for ⌘ on macOS and Ctrl elsewhere.",
                "mod 키는 macOS에서 ⌘, 그 외 운영체제에서는 Ctrl입니다.",
            ),
        );
        ui.separator();
        crate::settings::heading(ui, tr("Current shortcuts", "현재 단축키"));
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.query)
                .hint_text(tr("Search actions or keys", "동작 또는 키 검색"))
                .desired_width(f32::INFINITY),
        );
        let query = self.settings.query.trim().to_lowercase();
        let mut entries = Vec::new();
        for row in rows(&self.config, "keybindings").iter().rev() {
            let command = s(row, "command");
            let keys = label(row);
            if let Some(title) = binding_title(command, &keys, &query) {
                entries.push((title, command, keys));
            }
        }
        egui::Grid::new("shortcuts-grid")
            .striped(true)
            .min_col_width(170.)
            .show(ui, |ui| {
                for (title, command, keys) in entries {
                    ui.label(title).on_hover_text(command);
                    ui.label(RichText::new(keys).monospace().color(accent()));
                    if ui.small_button(tr("Assign", "지정")).clicked() {
                        self.settings.command = command.into();
                    }
                    ui.end_row();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_language_changes_labels_not_order_ids_or_search_hits() {
        use crate::locale::{Language, activate};
        let ids: Vec<_> = COMMANDS.iter().map(|&(id, _, _)| id).collect();
        assert_eq!(
            ids.len(),
            ids.iter().collect::<std::collections::HashSet<_>>().len()
        );
        for (language, korean) in [(Language::default(), false), (Language::Korean, true)] {
            activate(language);
            assert_eq!(
                palette_commands("  ").map(|(id, _)| id).collect::<Vec<_>>(),
                ids
            );
            for &(id, en, ko) in COMMANDS {
                assert!(!en.is_empty() && en.is_ascii() && !ko.is_ascii());
                let expected = if korean { ko } else { en };
                for query in [id, en, ko] {
                    assert!(
                        palette_commands(query).any(|row| row == (id, expected)),
                        "{id}: {query}"
                    );
                }
            }
            let shown = if korean {
                "프로젝트 설정 · 스크립트"
            } else {
                "Project settings"
            };
            for query in ["  pRoJEct SettINGs ", "스크립트", "project.SETTINGS"] {
                assert_eq!(
                    palette_commands(query).collect::<Vec<_>>(),
                    [("project.settings", shown)]
                );
            }
            assert!(palette_commands("missing-command-999").next().is_none());
        }
        activate(Language::default());
    }

    #[test]
    fn binding_names_search_both_languages_without_translating_ids_or_keys() {
        use crate::locale::{Language, activate};
        for (language, expected) in [
            (Language::English, "Show changes"),
            (Language::Korean, "변경 사항 보기"),
        ] {
            activate(language);
            for query in [
                "changes",
                "변경 사항",
                "보기 diff.toggle",
                "diff.toggle mod+d",
                "mod+d",
            ] {
                assert_eq!(binding_title("diff.toggle", "Mod+D", query), Some(expected));
            }
            assert_eq!(
                binding_title("custom.MyCommand", "Ctrl+R", "mycommand ctrl+r"),
                Some("custom.MyCommand")
            );
            assert_eq!(
                binding_title("custom.MyCommand", "Ctrl+R", "변경 사항"),
                None
            );
        }
        activate(Language::default());
    }

    #[test]
    fn exact_modifier_match() {
        let rule = json!({"shortcut":{"key":"k","modKey":true}});
        let actual = Modifiers {
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        assert!(fits(&rule, "k", actual, false));
        assert!(!fits(&rule, "k", actual | Modifiers::SHIFT, false));
        assert_eq!(key_id(Key::K), "k");
    }

    #[test]
    fn stash_binding_requires_only_the_platform_modifier() {
        let defaults: Vec<Value> =
            serde_json::from_str(include_str!("../server/contracts/keybindings.json")).unwrap();
        let binding = defaults
            .iter()
            .find(|v| v["command"] == "composer.stash")
            .unwrap();
        let platform = Modifiers {
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        assert!(fits(binding, "s", platform, false));
        for mods in [
            Modifiers::NONE,
            platform | Modifiers::SHIFT,
            platform | Modifiers::ALT,
        ] {
            assert!(!fits(binding, "s", mods, false));
        }
    }

    #[test]
    fn secondary_enter_shortcuts_only_move_when_primary_needs_mod() {
        let platform = Modifiers {
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        let defaults: Vec<Value> =
            serde_json::from_str(include_str!("../server/contracts/keybindings.json")).unwrap();
        let mut checked = 0;
        for binding in defaults
            .iter()
            .filter(|b| s(b, "command").starts_with("composer.send"))
        {
            let alt = binding["shortcut"]["altKey"] == true;
            let chord = if alt {
                platform | Modifiers::ALT
            } else {
                platform
            };
            assert!(fits(binding, "enter", chord, false));
            assert_eq!(fits(binding, "enter", chord, true), alt);
            assert_eq!(fits(binding, "enter", chord | Modifiers::SHIFT, true), !alt);
            checked += 1;
        }
        assert_eq!(checked, 5);
        let custom =
            json!({"command":"composer.sendBackground","shortcut":{"key":"b","modKey":true}});
        assert!(fits(&custom, "b", platform, true));
        let unrelated = json!({"command":"other","shortcut":{"key":"enter","modKey":true}});
        assert!(fits(&unrelated, "enter", platform, true));
    }
}
