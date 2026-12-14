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

mod alternate;
mod appearance;
mod appearance_menu;
pub(crate) mod areas;
mod binding_labels;
mod favorites;
mod file_picker;
pub(crate) mod find;
mod jump_hints;
mod keyboard;
mod new_thread;
mod organize;
mod path_completion;
mod picker;
mod recent;
mod reference;
mod settle;
mod stop;
mod unassigned;
pub(crate) use keyboard::{composer_id, insert_suggestion, take_send, take_suggestion};

pub(crate) fn draft_provider_eligible(config: &Value, provider: &Value, project: &str) -> bool {
    picker::eligible(config, provider, project)
}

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
    ("composer.mode", "Open permissions", "권한 메뉴 열기"),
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
#[cfg(test)]
fn palette_commands(query: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    palette_actions(query, false)
}

fn palette_actions(query: &str, forge: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    let query = query.trim().to_lowercase();
    COMMANDS.iter().filter_map(move |&(id, en, ko)| {
        let (en, ko) = if forge && id == "thread.copyReference" {
            ("Copy PR link", "PR 링크 복사")
        } else {
            (en, ko)
        };
        let matches = query.is_empty()
            || (id == "appearance.cycle" && appearance_menu::matches(&query))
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
        .or_else(|| binding_labels::names(id))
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

// Result order changes whenever a conversation is updated. A numeric position is
// not an identity, even for the single frame between pointer down and release.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PaletteVisit {
    environment: String,
    project: String,
    thread: String,
    generation: u64,
    clock: (i64, u64),
    archived: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PaletteTarget {
    Command(&'static str),
    Appearance(&'static str),
    NewThreadIn(egui::Id),
    Thread {
        project: String,
        root: String,
        thread: String,
    },
}

// Presentation never participates in target identity or keyboard selection.
enum PaletteLabel<'a> {
    Line(String),
    Recent { title: &'a str, project: &'a str },
}

impl PaletteVisit {
    fn show_recent(&self, query: &str) -> bool {
        !self.archived && query.trim().is_empty()
    }

    fn results<'a>(
        &self,
        query: &str,
        config: &Value,
        shell: &'a Value,
        forge: bool,
    ) -> Vec<(PaletteTarget, PaletteLabel<'a>)> {
        let mut entries = Vec::new();
        for (cmd, title) in palette_actions(query, forge) {
            let title = if cmd == "appearance.cycle" {
                tr("Change appearance", "화면 모드 변경")
            } else {
                title
            };
            // egui-winit turns even Mod+Shift+C into Event::Copy. Do not
            // advertise that inherited chord as a working PR action.
            if forge && cmd == "thread.copyReference" {
                entries.push((
                    PaletteTarget::Command(cmd),
                    PaletteLabel::Line(title.to_owned()),
                ));
                continue;
            }
            let shortcut = rows(config, "keybindings")
                .iter()
                .rev()
                .find(|r| r["command"] == cmd)
                .map(label)
                .unwrap_or_default();
            let name = if shortcut.is_empty() {
                title.to_owned()
            } else {
                format!("{title}      {shortcut}")
            };
            entries.push((PaletteTarget::Command(cmd), PaletteLabel::Line(name)));
        }
        // Native shell snapshots are local and may omit environmentId. If
        // present, the shell, project and thread must all name this visit.
        let valid = |row: &Value| {
            row["deletedAt"].is_null()
                && row
                    .get("environmentId")
                    .is_none_or(|v| v == &self.environment)
        };
        if self.environment.trim().is_empty() || !valid(shell) {
            return entries;
        }
        fn index(items: &[Value]) -> std::collections::HashMap<&str, Option<&Value>> {
            let mut unique = std::collections::HashMap::new();
            for item in items {
                let id = s(item, "id");
                if !id.trim().is_empty() {
                    unique
                        .entry(id)
                        .and_modify(|v| *v = None)
                        .or_insert(Some(item));
                }
            }
            unique
        }
        let projects = index(rows(shell, "projects"));
        let threads = rows(shell, "threads");
        let unique = index(threads);
        let query = query.trim().to_lowercase();
        let candidates = threads.iter().filter_map(|row| {
            let id = s(row, "id");
            let owner = projects.get(s(row, "projectId")).copied().flatten()?;
            let root = s(owner, "workspaceRoot");
            if !matches!(unique.get(id), Some(Some(_)))
                || !valid(row)
                || !valid(owner)
                || root.trim().is_empty()
                || row["archivedAt"].is_null() == self.archived
            {
                return None;
            }
            Some((owner, row))
        });
        let recent = self.show_recent(&query);
        let append = |(owner, row): (&'a Value, &'a Value)| {
            let project = s(owner, "title");
            let title = s(row, "title");
            let label = if recent {
                PaletteLabel::Recent { title, project }
            } else {
                let line = recent::full_name(project, title);
                if !query.is_empty() && !line.to_lowercase().contains(&query) {
                    return;
                }
                PaletteLabel::Line(line)
            };
            entries.push((
                PaletteTarget::Thread {
                    project: s(row, "projectId").into(),
                    root: s(owner, "workspaceRoot").into(),
                    thread: s(row, "id").into(),
                },
                label,
            ));
        };
        if recent {
            if shell["archivedAt"].is_null() {
                recent::ranked(candidates, &self.thread, &config["settings"]).for_each(append);
            }
        } else {
            candidates.for_each(append);
        }
        entries
    }
}

/// Only the permission trigger in the current composer owns this gesture.
/// A new-thread trigger that is not visible never redirects to the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PermissionAnchor {
    Context,
    Queue,
}

#[derive(PartialEq, Eq, Hash)]
struct PermissionVisit {
    route: PaletteVisit,
    anchor: PermissionAnchor,
    profile: egui::Id,
}

struct PermissionRequest {
    visit: PermissionVisit,
    pass: u64,
    from_palette: bool,
}

impl PermissionRequest {
    // A peek from the earlier Queue rail must not steal a Context request.
    // A stale claim, on the other hand, is always terminal.
    fn claim(
        slot: &mut Option<Self>,
        pass: u64,
        current: Option<PermissionVisit>,
        anchor: PermissionAnchor,
    ) -> bool {
        let Some(request) = slot.as_ref() else {
            return false;
        };
        if request.pass != pass || Some(&request.visit) != current.as_ref() {
            *slot = None;
            return false;
        }
        if request.visit.anchor != anchor {
            return false;
        }
        *slot = None;
        true
    }
}

#[derive(Default)]
pub struct Commands {
    appearance_notice: Option<appearance::Notice>,
    appearance_page: Option<appearance_menu::Page>,
    files: Option<file_picker::Page>,
    settle: settle::Guard,
    stop: settle::Guard,
    copy_pr: settle::Guard,
    forge_palette: bool,
    pin: settle::Guard,
    archive: settle::Guard,
    favorite_change: Option<favorites::Change>,
    permission_request: Option<PermissionRequest>,
    pub palette: bool,
    new_thread: Option<new_thread::Chooser>,
    pub(crate) picker: picker::Picker,
    pub(crate) paths: path_completion::Completion,
    pub composer_focus: bool,
    pub recall: keyboard::Recall,
    ime_owner: Option<egui::Id>,
    pub search_focus: bool,
    pub find: bool,
    pub find_query: String,
    pub find_index: usize,
    pub scroll_to: Option<String>,
    find_jump: Option<find::Jump>,
    find_session: Option<find::Session>,
    pub back: Vec<(String, String)>,
    pub forward: Vec<(String, String)>,
    pub history_move: bool,
    pub force_local: bool,
    pub(crate) blank_visit: Option<(egui::Id, u64)>,
    pub maximized: bool,
    pub previous_panel: Panel,
    pub after_send: Option<String>,
    pub(crate) send_new: Option<new_thread::after_send::Plan>,
    pub(crate) advance: Option<(u64, crate::inbox::navigation::Advance)>,
    query: String,
    palette_visit: Option<PaletteVisit>,
    palette_sequence: Option<u64>,
    highlighted: Option<PaletteTarget>,
    auto_focus: bool,
    repeat_escape: bool,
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

// consume_key ignores extra Shift/Alt. Let configured chords such as
// Mod+Shift+O (new thread) and Mod+Shift+S (settle thread) resolve normally.
fn take_file_key(events: &mut Vec<egui::Event>, target: Key) -> Option<bool> {
    let mut matched = None;
    let mut presses = 0;
    events.retain(|event| {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            repeat,
            ..
        } = event
        {
            presses += 1;
            if *key == target
                && modifiers.matches_exact(Modifiers::COMMAND)
                && !(modifiers.ctrl && modifiers.mac_cmd)
            {
                matched = Some(!repeat);
                return false;
            }
        }
        true
    });
    matched.map(|fresh| fresh && presses == 1)
}

fn queue_owns_enter(detail: &Value) -> bool {
    rows(detail, "runs").iter().any(|run| {
        run["status"] == "queued"
            && run["completedAt"].is_null()
            && !rows(detail, "messages").iter().any(|message| {
                message["id"] == run["userMessageId"]
                    && (!message["delegatedCompletion"].is_null()
                        || !message["notification"].is_null())
            })
    })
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
    pub(crate) fn usage_binding(&self, key: Key, mods: Modifiers) -> Option<&str> {
        if self.commands.ime_owner.is_some()
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.find
            || self.rename.is_some()
        {
            return None;
        }
        self.shortcut_binding(key, mods, false, false)
            .active
            .map(|b| s(b, "command"))
    }

    fn shortcut_binding(
        &self,
        key: Key,
        mods: Modifiers,
        requires_modifier: bool,
        editable: bool,
    ) -> unassigned::Decision<'_> {
        unassigned::resolve(
            rows(&self.config, "keybindings"),
            &key_id(key),
            mods,
            requires_modifier,
            |condition| self.shortcut_when(condition, editable),
        )
    }

    fn shortcut_when(&self, v: &Value, editing: bool) -> bool {
        self.when_with_empty(v, editing, self.draft.text.is_empty())
    }

    fn when_with_empty(&self, v: &Value, editing: bool, empty: bool) -> bool {
        if v.is_null() {
            return true;
        }
        match s(v, "type") {
            "and" => {
                self.when_with_empty(&v["left"], editing, empty)
                    && self.when_with_empty(&v["right"], editing, empty)
            }
            "or" => {
                self.when_with_empty(&v["left"], editing, empty)
                    || self.when_with_empty(&v["right"], editing, empty)
            }
            "not" => !self.when_with_empty(&v["node"], editing, empty),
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
                "composerEmpty" => empty,
                "draftThreadRoute" => rows(&self.detail, "runs").is_empty(),
                "turnRunning" => rows(&self.detail, "runs")
                    .iter()
                    .any(|r| r["completedAt"].is_null()),
                _ => false,
            },
            _ => false,
        }
    }

    // Opening a menu is not a runtime-mode choice. Its controls independently
    // revalidate policy and folder restrictions before handling a user pick.
    fn permission_visit(&self, ctx: &Context, from_palette: bool) -> Option<PermissionVisit> {
        let palette = egui::Id::new("command-palette");
        if self.outputs_sheet_layout(ctx)
            || egui::Popup::is_any_open(ctx)
            || ctx.memory(|m| {
                m.top_modal_layer()
                    .is_some_and(|l| !from_palette || l.id != palette)
            })
            || ctx.input(|i| {
                !i.focused
                    || i.events
                        .iter()
                        .any(|e| matches!(e, egui::Event::Ime(_) | egui::Event::WindowFocused(_)))
            })
        {
            return None;
        }
        if ctx.wants_keyboard_input()
            && let Some(id) = ctx.memory(|m| m.focused())
            && id != composer_id(&self.thread)
            && !(from_palette
                && ctx
                    .read_response(id)
                    .is_some_and(|r| r.layer_id.id == palette))
        {
            return None;
        }
        self.permission_menu_scope()
    }

    // Pointer, shortcut and final selection must all start from a live,
    // writable checkout. A known but no longer supported *current* mode is
    // not a reason to hide an otherwise valid alternative.
    pub(crate) fn permission_menu_ready(&self) -> bool {
        self.permission_menu_scope().is_some()
    }

    pub(crate) fn permission_owner_id(&self) -> Option<egui::Id> {
        self.permission_menu_scope().map(egui::Id::new)
    }

    fn permission_menu_scope(&self) -> Option<PermissionVisit> {
        if self.commands.ime_owner.is_some()
            || self.permission_pending()
            || self.guest.dialog_open()
            || self.inbox.tag_dialog_open()
            || self.tools.review.dialog_open()
            || self.jobs.busy(Job::ApplyPermission)
            || !self.permission_limits_ready()
            || self.settings.visible
            || self.commands.palette
            || self.commands.picker.open()
            || self.commands.find
            || self.rename.is_some()
            || self.stash_open
            || self.moving.is_some()
            || self.rewind.is_some()
            || self.forge.open()
            || self.tools.panel == Panel::Device
            || (self.tools.panel != Panel::None && self.commands.maximized)
            || (self.tools.panel == Panel::Terminal && self.tools.terminals.focused)
            || (self.tools.panel == Panel::Browser && self.tools.browser.focused)
            || self.sending.is_some()
            || self.voice.busy()
            || [
                Job::Setup,
                Job::Attachment,
                Job::Create,
                Job::Mutate,
                Job::Send,
                Job::Access,
                Job::GrantFolder,
                Job::Guest,
                Job::Rewind,
                Job::ModeLimits,
            ]
            .into_iter()
            .any(|job| self.jobs.busy(job))
        {
            return None;
        }
        let t = self.command_target()?;
        let p = self.settings.ready_checkout(&t)?;
        let thread = &t.detail["thread"];
        let route = self.palette_visit();
        let selection = &thread["modelSelection"];
        if !self.jobs.provider_catalog_ready(route.clock)
            || crate::chat::prompt_pending(t.row, t.detail)
            || [t.row, thread].iter().any(|row| {
                !row["guestShare"].is_null()
                    || matches!(
                        s(&row["handoff"], "state"),
                        "pending" | "moving" | "departing" | "departed"
                    )
                    || row
                        .get("providerInstanceId")
                        .is_some_and(|v| v != &self.provider)
                    || row.get("runtimeMode").is_some_and(|v| v != &self.runtime)
                    || row.get("modelSelection").is_some_and(|v| {
                        v["instanceId"] != self.provider || v["model"] != self.model
                    })
            })
            || selection["instanceId"] != self.provider
            || selection["model"] != self.model
            || self.model.trim().is_empty()
            || thread["runtimeMode"] != self.runtime
            || crate::chat::known_mode_label(&self.runtime).is_none()
        {
            return None;
        }
        let config = &self.config;
        let mut entries = rows(config, "providers")
            .iter()
            .filter(|row| row["instanceId"] == self.provider);
        let entry = entries.next()?;
        let policy = crate::settings::Policy::from_config(config);
        let modes = rows(entry, "supportedRuntimeModes");
        if entries.next().is_some()
            || !picker::eligible(config, entry, t.project)
            || !modes.iter().filter_map(Value::as_str).any(|mode| {
                crate::chat::known_mode_label(mode).is_some()
                    && !policy.mode_denied(mode)
                    && self.settings.accounts.blocked(mode).is_none()
            })
        {
            return None;
        }
        let restricted = [
            "approval-required",
            "auto-accept-edits",
            "auto",
            "full-access",
        ]
        .map(|mode| self.settings.accounts.blocked(mode).is_some());
        let settings = &config["settings"];
        let driver = s(entry, "driver");
        Some(PermissionVisit {
            route,
            anchor: if self.fresh_composer {
                PermissionAnchor::Context
            } else {
                PermissionAnchor::Queue
            },
            profile: egui::Id::new((
                &p["workspaceRoot"],
                &thread["worktreePath"],
                selection,
                &self.runtime,
                driver,
                restricted,
                &entry["auth"],
                &entry["supportedRuntimeModes"],
                &config["managedPolicy"],
                &settings["providers"][driver],
                &settings["providerInstances"][self.provider.as_str()],
                &settings["projectSettingsOverrides"][t.project]["providerInstances"]
                    [self.provider.as_str()],
            )),
        })
    }

    fn request_permission_menu(&mut self, ctx: &Context, from_palette: bool) {
        self.commands.permission_request = None;
        let Some(visit) = self.permission_visit(ctx, from_palette) else {
            return;
        };
        // Shortcuts run before the composer. A palette pick is made after the
        // composer, so only that path gets the immediately following pass.
        let Some(pass) = ctx
            .cumulative_pass_nr()
            .checked_add(u64::from(from_palette))
        else {
            return;
        };
        self.commands.permission_request = Some(PermissionRequest {
            visit,
            pass,
            from_palette,
        });
        if from_palette {
            ctx.request_repaint();
        }
    }

    pub(crate) fn take_permission_menu_request(
        &mut self,
        ctx: &Context,
        anchor: PermissionAnchor,
    ) -> bool {
        let Some(request) = self.commands.permission_request.as_ref() else {
            return false;
        };
        let current = self.permission_visit(ctx, request.from_palette);
        PermissionRequest::claim(
            &mut self.commands.permission_request,
            ctx.cumulative_pass_nr(),
            current,
            anchor,
        )
    }

    pub fn shortcuts(&mut self, ctx: &Context) {
        self.observe_send_new(ctx);
        if self.commands.new_thread.is_some() || self.commands.permission_request.is_some() {
            self.commands.advance = None;
        } else {
            self.observe_advance(ctx);
        }
        // An unused palette intent expires on any intervening input, including
        // an IME Commit, Escape or a click intended for the old popup.
        if let Some(request) = &self.commands.permission_request
            && (request.pass != ctx.cumulative_pass_nr()
                || ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Key { pressed: true, .. }
                                | egui::Event::PointerButton { .. }
                                | egui::Event::Ime(_)
                                | egui::Event::Text(_)
                                | egui::Event::Paste(_)
                                | egui::Event::Cut
                                | egui::Event::WindowFocused(_)
                        )
                    })
                }))
        {
            self.commands.permission_request = None;
        }
        let ime = self.commands.begin_keyboard_frame(ctx, &self.thread);
        self.commands.ignore_held_escape(ctx);
        let forge_was_open = self.forge.open();
        let pr_owner = reference::observe(self, ctx);
        let stop_owner = stop::observe(self, ctx);
        let settle_owner = settle::observe(self, ctx);
        let (pin_owner, archive_owner) = organize::observe(self, ctx);
        let modal = self.moving.is_some() || self.rewind.is_some();
        let settings =
            !ime && !modal && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma));
        let permission_closed = self.displace_permission_menu(ctx, settings || modal);
        let displaced = self
            .commands
            .picker
            .take_input_barrier(ctx, settings || self.settings.visible || modal);
        if settings {
            self.open_settings(0);
            return;
        }
        if ime
            || displaced
            || permission_closed
            || self.composer_covered()
            || self.rename.is_some()
            || self.mention_key(ctx)
        {
            return;
        }
        if self.commands.palette && self.commands.files.is_some() {
            self.file_picker_keys(ctx);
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
        if let Some(open) = ctx.input_mut(|i| take_file_key(&mut i.events, Key::O)) {
            if open && ctx.input(|i| i.focused) {
                self.pick_folder();
            }
            return;
        }
        // The focused editor owns Mod+S. A modified but unfocused file must
        // not steal a composer stash, nor should a clean file stash the chat.
        if !self.commands.composer_focus
            && self.tools.dirty()
            && let Some(save) = ctx.input_mut(|i| take_file_key(&mut i.events, Key::S))
        {
            if save && ctx.input(|i| i.focused) {
                self.save_file();
            }
            return;
        }
        let previous_order = self.begin_thread_navigation(ctx);
        let mut events = ctx.input(|i| {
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
        let single_key = events.len() == 1;
        // Reject a mixed focus shortcut before another command can use Enter.
        // A focused sidebar row would otherwise also simulate a Space click.
        if !single_key
            && self.tools.panel == Panel::None
            && !self.forge.open()
            && new_thread::cancel_mixed(ctx, |key, mods| {
                self.shortcut_binding(key, mods, requires_modifier, editable)
                    .active
                    .is_some_and(|b| {
                        areas::handles(s(b, "command")) || b["command"] == "threadPanel.toggle"
                    })
            })
        {
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Space,
                            pressed: true,
                            ..
                        }
                    )
                })
            });
            return;
        }
        if !single_key
            && new_thread::cancel_mixed(ctx, |key, mods| {
                self.shortcut_binding(key, mods, requires_modifier, editable)
                    .active
                    .is_some_and(|b| {
                        matches!(
                            s(b, "command"),
                            "chat.new" | "filePicker.toggle" | "projectSearch.toggle"
                        )
                    })
            })
        {
            return;
        }
        let navigation = self.commands.new_thread.is_none()
            && self.commands.permission_request.is_none()
            && self.thread_navigation_owns_keys(ctx);
        // A navigation chord and Enter in either order must not submit a
        // draft. Leave unrelated editors and terminal shortcuts alone.
        if navigation
            && !single_key
            && new_thread::cancel_mixed(ctx, |key, mods| {
                self.shortcut_binding(key, mods, requires_modifier, editable)
                    .active
                    .is_some_and(|b| crate::inbox::navigation::handles(s(b, "command")))
            })
        {
            return;
        }
        alternate::guard(self, ctx, &mut events, requires_modifier, editable);
        for (key, mods, repeat) in events {
            let decision = self.shortcut_binding(key, mods, requires_modifier, editable);
            let binding = decision.active;
            // A removed secondary send must not fall through to the editor's
            // primary Enter. fits() has already shifted it if Mod is primary.
            // A queued head still owns its chord even if steering is disabled.
            if key == Key::Enter
                && self.commands.composer_focus
                && (decision
                    .removed
                    .is_some_and(|r| s(r, "command").starts_with("composer.send"))
                    || decision.removed.or(binding).is_some_and(|rule| {
                        rule["command"] == "thread.steerQueuedMessage"
                            && self.when_with_empty(
                                &rule["whenAst"],
                                editable,
                                self.draft.text.is_empty() && self.draft.attachments.is_empty(),
                            )
                            && queue_owns_enter(&self.detail)
                    }))
            {
                // consume_key also matches extra Shift/Alt on other events.
                ctx.input_mut(|i| {
                    i.events.retain(|e| {
                        !matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if *modifiers == mods)
                    });
                });
                continue;
            }
            // For example, attachment-only drafts don't satisfy the Ctrl
            // queue claim. Don't promote another secondary send beneath it;
            // leave this input to the same primary editor as before.
            if key == Key::Enter
                && self.commands.composer_focus
                && decision
                    .removed
                    .is_some_and(|r| r["command"] == "thread.steerQueuedMessage")
            {
                continue;
            }
            if binding.is_some_and(|b| b["command"] == "chat.new") {
                // Only the resolved shortcut, never the generic palette action.
                ctx.input_mut(|i| i.consume_key(mods, key));
                if single_key && !repeat {
                    self.shortcut_new_thread(ctx);
                }
                continue;
            }
            let command = binding.map(|b| s(b, "command").to_owned());
            // The file and chat share the resolved Find shortcut, never
            // the query. An expired document does not redirect to chat.
            if command.as_deref() == Some("chat.find")
                && self.tools.panel == Panel::Files
                && self.tools.owns_file_find_keys(ctx)
            {
                if single_key && !repeat && self.allow_file_find(ctx) {
                    self.tools.focus_file_find(ctx);
                }
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if let Some(action) = command.as_deref()
                && areas::handles(action)
                && self.tools.panel == Panel::None
                && !self.forge.open()
            {
                if single_key && !repeat {
                    areas::begin(self, ctx, action == "workspace.focusPrevious");
                }
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if command.as_deref() == Some("threadPanel.toggle") {
                if single_key
                    && !repeat
                    && self.commands.new_thread.is_none()
                    && self.commands.permission_request.is_none()
                {
                    self.request_thread_details(ctx);
                }
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if command.as_deref() == Some("thread.copyReference")
                && (forge_was_open || self.forge.open())
            {
                if single_key
                    && !repeat
                    && !editable
                    && let Some(owner) = pr_owner
                {
                    self.commands.copy_pr.shortcut(ctx, owner);
                    if self.perform(ctx, "thread.copyReference") {
                        ctx.input_mut(|i| i.consume_key(mods, key));
                    }
                }
                continue;
            }
            if let Some(cmd) = command
                .as_deref()
                .filter(|cmd| crate::inbox::navigation::handles(cmd))
            {
                if navigation {
                    ctx.input_mut(|i| i.consume_key(mods, key));
                    if single_key && !repeat {
                        self.navigate_thread_shortcut(ctx, cmd, previous_order);
                    }
                }
                continue;
            }
            let opens_menu = matches!(
                command.as_deref(),
                Some("composer.mode" | "composer.effort")
            );
            if opens_menu
                && (repeat
                    || !single_key
                    || ctx.input(|i| {
                        i.events.iter().any(|e| {
                            matches!(
                                e,
                                egui::Event::PointerButton { .. }
                                    | egui::Event::Text(_)
                                    | egui::Event::Paste(_)
                                    | egui::Event::Cut
                            )
                        })
                    }))
            {
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if command.as_deref() == Some("composer.effort") {
                // A request to reveal the current effort, not a model selection.
                // The active trigger must still claim it in this same UI pass.
                if !self.commands.find
                    && !self.permission_pending()
                    && !self.forge.open()
                    && !self.stash_open
                    && !self.guest.dialog_open()
                    && !self.inbox.tag_dialog_open()
                    && !self.tools.review.dialog_open()
                    && !self.outputs_sheet_layout(ctx)
                    && !self.voice.busy()
                    && self.sending.is_none()
                    && ![Job::Send, Job::Create, Job::Mutate, Job::Attachment]
                        .into_iter()
                        .any(|job| self.jobs.busy(job))
                    && !egui::Popup::is_any_open(ctx)
                    && ctx.memory(|m| m.top_modal_layer().is_none())
                    && ctx.input(|i| {
                        i.focused
                            && !i.pointer.any_down()
                            && !i.events.iter().any(|e| {
                                matches!(e, egui::Event::Ime(_) | egui::Event::WindowFocused(_))
                            })
                    })
                {
                    self.observe_model_picker();
                    self.commands.picker.request_effort(
                        ctx,
                        &self.config,
                        (&self.provider, &self.model),
                    );
                }
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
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
            if let Some(cmd @ ("filePicker.toggle" | "projectSearch.toggle")) = command.as_deref() {
                if single_key && !repeat && appearance::clean_chord(ctx) {
                    self.open_file_picker(ctx, false, cmd);
                }
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if command.as_deref() == Some("appearance.cycle") {
                if single_key && !repeat && appearance::clean_chord(ctx) {
                    self.perform(ctx, "appearance.cycle");
                }
                ctx.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if command.as_deref() == Some("thread.editQueuedMessage") {
                if single_key && self.request_queued_edit(ctx, repeat) {
                    ctx.input_mut(|i| i.consume_key(mods, key));
                }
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
            if let Some(
                action @ ("thread.settle" | "thread.pin" | "thread.archive" | "thread.stop"),
            ) = command.as_deref()
            {
                let (guard, owner) = match action {
                    "thread.stop" => (&mut self.commands.stop, stop_owner),
                    "thread.pin" => (&mut self.commands.pin, pin_owner),
                    "thread.archive" => (&mut self.commands.archive, archive_owner),
                    _ => (&mut self.commands.settle, settle_owner),
                };
                // Do not turn the former modified-S save collision into
                // a different write. Unrelated custom bindings still win.
                let collision = key == Key::S
                    && mods.command
                    && !self.commands.composer_focus
                    && self.tools.dirty();
                if single_key
                    && !repeat
                    && !collision
                    && let Some(owner) = owner
                {
                    guard.shortcut(ctx, owner);
                    self.perform(ctx, action);
                }
                ctx.input_mut(|i| {
                    i.events.retain(|e| {
                        !matches!(e, egui::Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && *modifiers == mods)
                    });
                });
                continue;
            }
            let launch =
                command.as_deref() == Some("composer.sendAndNewThread") && single_key && !repeat;
            if launch {
                self.commands.send_new = self.plan_send_new(ctx, key, mods);
            }
            let next = if command.as_deref() == Some("composer.sendAndNextThread")
                && navigation
                && single_key
                && !repeat
                && ctx.input(|i| {
                    i.focused
                        && !i.pointer.any_down()
                        && i.raw.dropped_files.is_empty()
                        && i.raw.events.iter().all(|e| {
                            matches!(
                                e,
                                egui::Event::Key { .. }
                                    | egui::Event::MouseMoved(_)
                                    | egui::Event::PointerMoved(_)
                            )
                        })
                }) {
                self.plan_advance(previous_order)
            } else {
                None
            };
            if let Some(command) = command
                && self.perform(ctx, &command)
            {
                if command == "composer.sendAndNextThread" && self.sending.is_some() {
                    self.commands.advance = next.map(|plan| (self.jobs.last_issued(), plan));
                }
                ctx.input_mut(|i| {
                    i.consume_key(mods, key);
                });
            }
            if launch {
                self.issue_send_new();
            }
        }
    }

    fn allow_file_find(&self, ctx: &Context) -> bool {
        self.owns_file()
            && !self.commands.find
            && self.commands.new_thread.is_none()
            && self.commands.permission_request.is_none()
            && !self.jobs.busy(Job::Read)
            && !self.permission_pending()
            && !self.forge.open()
            && !self.stash_open
            && !self.guest.dialog_open()
            && !self.inbox.tag_dialog_open()
            && !self.tools.review.dialog_open()
            && !self.outputs_sheet_layout(ctx)
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && ctx.input(|i| {
                i.focused
                    && !i.pointer.any_down()
                    && i.raw.dropped_files.is_empty()
                    && i.raw.events.iter().all(|event| {
                        matches!(
                            event,
                            egui::Event::Key { .. }
                                | egui::Event::PointerMoved(_)
                                | egui::Event::MouseMoved(_)
                        )
                    })
            })
    }

    fn palette_visit(&self) -> PaletteVisit {
        PaletteVisit {
            environment: s(&self.config["environment"], "environmentId").into(),
            project: self.project.clone(),
            thread: self.thread.clone(),
            generation: self.generation,
            clock: self.jobs.provider_clock(),
            archived: self.archived,
        }
    }

    pub fn show_palette(&mut self) {
        self.commands.forge_palette = self.forge.open();
        self.commands
            .open_palette(self.palette_visit(), &self.shell);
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
        if matches!(cmd, "thread.pin" | "thread.archive") && !organize::claim(self, ctx, cmd) {
            return false;
        }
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
            "appearance.cycle"=>self.commands.appearance_notice=Some(appearance::cycle(ctx,&mut self.settings.prefs.theme)),
            "chat.find"=>self.commands.open_find(ctx,self.find_visit()),
            "filePicker.toggle" | "projectSearch.toggle" =>self.open_file_picker(ctx,true,cmd),
            "navigation.back" if self.forge.open()=>self.forge_back(),
            "navigation.back"=>self.history(true),
            "navigation.forward"=>self.history(false),
            "workspace.focusNext"|"workspace.focusPrevious"=>{
                if self.commands.composer_focus{self.commands.search_focus=true;self.hidden=false;}
                else{self.focus=true;}
            }
            "rightPanel.toggle"|"rightPanel.close"|"view.reopenClosed"|"rightPanel.new"=>{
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
            "composer.mode"=>self.request_permission_menu(ctx, false),
            "composer.stash"=>self.stash(),
            "composer.sendAndNewThread"|"composer.sendAndNextThread"|"composer.sendBackground"|"composer.sendAlternate"=>{
                if !self.commands.composer_focus || !self.can_send_draft(){return false;}
                let running=rows(&self.detail,"runs").iter().any(|r|r["completedAt"].is_null());
                self.send_message(running);
                if self.sending.is_some(){self.commands.after_send=Some(cmd.to_owned());}
            }
            "thread.next"=>self.step_thread(1,None),
            "thread.previous"=>self.step_thread(-1,None),
            "thread.stop"=>{
                if !stop::take(self,ctx) {return false;}
                self.command(Job::Mutate,json!({"type":"thread.stop"}));
            }
            "thread.pin"=>self.command(Job::Mutate,json!({"type":if self.detail["thread"]["pinnedAt"].is_string(){"thread.unpin"}else{"thread.pin"}})),
            "thread.archive"=>self.command(Job::Mutate,json!({"type":if self.detail["thread"]["archivedAt"].is_string(){"thread.unarchive"}else{"thread.archive"}})),
            "thread.settle"=>{
                let Some(action)=settle::take(self,ctx) else{return false;};
                self.command(Job::Mutate,action);
            }
            "thread.copyReference" if self.forge.open()=>{
                let Some(url) = reference::take(self,ctx) else {return false;};
                ctx.copy_text(url.to_owned());
            }
            "thread.copyReference"=>ctx.copy_text(format!("t3code://thread/{}/{}",s(&self.config["environment"],"environmentId"),self.thread)),
            other if other.starts_with("thread.jump.")=>{
                if let Ok(idx)=other[12..].parse::<usize>(){self.step_thread(0,Some(idx.saturating_sub(1)));}
            }
            _=>return false,
        }
        true
    }

    pub fn command_windows(&mut self, ctx: &Context) {
        // Both real composer anchors have now had their chance. Never reopen
        // an omitted or hidden menu when the conversation becomes visible.
        self.commands.permission_request = None;
        if self.commands.picker.open() {
            self.model_window_with_settings(ctx);
        }
        if self.commands.files.is_some() {
            self.file_picker_window(ctx);
        } else if self.commands.new_thread.is_some() {
            self.new_thread_window(ctx);
        } else if self.commands.palette {
            let visit = self.palette_visit();
            let project_offer = self.palette_project_offer(ctx);
            if let Some(target) = self.commands.palette_window(
                ctx,
                &visit,
                &self.config,
                &self.shell,
                project_offer,
                &self.settings.prefs.theme,
            ) && self.palette_visit() == visit
            {
                match target {
                    PaletteTarget::NewThreadIn(stamp) => self.open_palette_projects(ctx, stamp),
                    PaletteTarget::Appearance(mode) => {
                        self.settings.prefs.theme = mode.into();
                        self.commands.appearance_notice = None;
                        ctx.request_repaint();
                    }
                    PaletteTarget::Command("thread.copyReference")
                        if self.commands.forge_palette != self.forge.open() => {}
                    PaletteTarget::Command("composer.mode") => {
                        self.request_permission_menu(ctx, true)
                    }
                    PaletteTarget::Command(cmd) => {
                        self.perform(ctx, cmd);
                    }
                    PaletteTarget::Thread {
                        project, thread, ..
                    } => {
                        if !self.jobs.busy(Job::Handoff) && !self.jobs.busy(Job::MoveThread) {
                            self.switch(project, thread);
                        }
                    }
                }
            }
        }
        if self.commands.find {
            let covered = self.composer_covered()
                || self.commands.palette
                || self.commands.picker.open()
                || self.commands.new_thread.is_some()
                || self.rename.is_some()
                || self.stash_open
                || self.guest.dialog_open()
                || self.inbox.tag_dialog_open()
                || self.tools.review.dialog_open()
                || (self.tools.panel == Panel::Terminal && self.tools.terminals.focused)
                || (self.tools.panel == Panel::Browser && self.tools.browser.focused);
            let visit = self.find_visit();
            self.commands.find_window(ctx, &self.detail, covered, visit);
        }
        appearance::paint(
            ctx,
            &self.settings.prefs.theme,
            &mut self.commands.appearance_notice,
        );
    }

    pub fn shortcut_settings(&mut self, ui: &mut Ui) {
        use crate::settings::forms::keybindings::{Scope, show};
        let root = s(&self.config, "keybindingsConfigPath");
        let environment = s(&self.config["environment"], "environmentId");
        let ready = !root.is_empty()
            && !environment.is_empty()
            && ![Job::Bindings, Job::CustomKeys, Job::Config]
                .into_iter()
                .any(|job| self.jobs.busy(job));
        // A button press must still belong to this visit and this list on release.
        // Keep the editors independent so a refresh never discards typed text.
        let target = ui.id().with((
            self.generation,
            self.jobs.provider_clock(),
            &self.project,
            &self.thread,
            self.archived,
            environment,
            root,
            &self.config["keybindings"],
            &self.settings.custom["bindings"],
        ));
        let scope = Scope {
            target,
            ready,
            composing: self.commands.ime_owner.is_some(),
        };
        if let Some((method, input)) = show(
            ui,
            &mut self.settings,
            &self.config,
            scope,
            COMMANDS,
            binding_title,
        ) {
            self.request_binding(method, input);
        }
    }
}

impl Commands {
    fn open_palette(&mut self, visit: PaletteVisit, shell: &Value) {
        self.new_thread = None;
        self.appearance_page = None;
        self.files = None;
        self.palette = true;
        self.picker.close();
        self.settle.open_palette();
        self.stop.open_palette();
        self.copy_pr.open_palette();
        self.pin.open_palette();
        self.archive.open_palette();
        self.palette_visit = Some(visit);
        self.palette_sequence = shell["snapshotSequence"].as_u64();
        self.highlighted = None;
        self.query.clear();
        self.auto_focus = true;
    }

    fn ignore_held_escape(&mut self, ctx: &Context) {
        // The child took Esc. Never dismiss its parent via the same key repeat.
        self.repeat_escape = self.palette
            && ctx.input_mut(|i| {
                let mut held = false;
                i.events.retain(|e| {
                    let repeat = matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Escape,
                            pressed: true,
                            repeat: true,
                            ..
                        }
                    );
                    held |= repeat;
                    !repeat
                });
                held && i.focused
                    && i.events.iter().all(|e| {
                        matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_))
                    })
            });
    }

    fn palette_window(
        &mut self,
        ctx: &Context,
        visit: &PaletteVisit,
        config: &Value,
        shell: &Value,
        project_offer: Option<egui::Id>,
        current_mode: &str,
    ) -> Option<PaletteTarget> {
        let sequence = shell["snapshotSequence"].as_u64();
        if self.palette_visit.as_ref() != Some(visit) || sequence < self.palette_sequence {
            if let Some(page) = self.appearance_page.take() {
                page.clear(ctx);
            }
            self.palette = false;
            self.highlighted = None;
            return None;
        }
        self.palette_sequence = sequence;
        let mut selected = None;
        let composing = self.ime_owner.is_some()
            || ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Ime(egui::ImeEvent::Preedit(_) | egui::ImeEvent::Commit(_))
                    )
                })
            });
        // Inspect the whole activation before the field consumes any keys.
        let activation = new_thread::palette_activation(ctx);
        let mut back = false;
        let child = self.appearance_page.is_some();
        let returning = self.auto_focus
            && matches!(
                self.highlighted,
                Some(PaletteTarget::Command(
                    "appearance.cycle" | "filePicker.toggle" | "projectSearch.toggle"
                ))
            );

        let modal = egui::Modal::new(egui::Id::new("command-palette")).show(ctx, |ui| {
            ui.set_width(515_f32.min(ctx.content_rect().width() - 100.));
            let field = if let Some(page) = &self.appearance_page {
                page.input(ui, &mut self.query, activation, &mut back)
            } else {
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .desired_width(f32::INFINITY)
                        .hint_text(tr(
                            "Search commands, projects, and threads...",
                            "명령, 대화, 프로젝트 검색",
                        )),
                )
            };
            let reset = self.auto_focus || field.changed();
            // egui clears focus on Escape before shortcuts see the events.
            // Recover only our own previously focused field on an isolated
            // repeat, never steal focus from a new editor or a button.
            if self.auto_focus
                || (self.repeat_escape
                    && !child
                    && !composing
                    && ctx.memory(|m| m.focused().is_none() && m.had_focus_last_frame(field.id)))
            {
                field.request_focus();
                self.auto_focus = false;
            }
            let mut entries = if child {
                appearance_menu::options(&self.query, current_mode)
            } else {
                visit.results(&self.query, config, shell, self.forge_palette)
            };
            if let Some(stamp) = project_offer
                && !child
                && visit.show_recent(&self.query)
                && !self.forge_palette
            {
                // A submenu, not a bindable command. Keep the default Enter
                // action and every existing command ahead of the new entry.
                let at = entries.partition_point(|(t, _)| matches!(t, PaletteTarget::Command(_)));
                entries.insert(
                    at,
                    (
                        PaletteTarget::NewThreadIn(stamp),
                        PaletteLabel::Line(
                            tr("New thread in...", "다음에서 새 스레드...").to_owned(),
                        ),
                    ),
                );
            }
            if entries.is_empty() {
                self.highlighted = None;
                caption(
                    ui,
                    tr(
                        "No matching commands, projects, or threads.",
                        "일치하는 항목이 없습니다.",
                    ),
                );
                return;
            }
            // A disappearing choice remains disarmed until an explicit edit,
            // arrow or click. Never clamp it onto an unrelated row.
            let mut cursor = if reset && !returning {
                Some(0)
            } else {
                entries
                    .iter()
                    .position(|(key, _)| self.highlighted.as_ref() == Some(key))
            };
            let previous = cursor;
            if !composing && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                cursor = Some(cursor.map_or(0, |i| (i + 1) % entries.len()));
            }
            if !composing && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                cursor = Some((cursor.unwrap_or(0) + entries.len() - 1) % entries.len());
            }
            self.highlighted = cursor.map(|i| entries[i].0.clone());
            let enter = !composing && !reset && ui.input(|i| i.key_pressed(Key::Enter));
            // A filtered parent can leave only one row of available height
            // in the centered modal. Reserve the three child rows together
            // rather than making Dark invisible behind that old scroll clip.
            let mut list = egui::ScrollArea::vertical().max_height(370.);
            if child {
                let rows = 3. * 34. + 2. * ui.spacing().item_spacing.y + 4.;
                let room = (ctx.content_rect().height() - 100.).clamp(1., 370.);
                list = list
                    .id_salt("appearance-choices")
                    .min_scrolled_height(rows.min(room));
            }
            list.show(ui, |ui| {
                let mut heading = visit.show_recent(&self.query);
                for (i, (key, text)) in entries.iter().enumerate() {
                    if heading && matches!(key, PaletteTarget::Thread { .. }) {
                        recent::heading(ui);
                        heading = false;
                    }
                    let active = cursor == Some(i);
                    let icon = match key {
                        PaletteTarget::Thread { .. } => Icon::Chat,
                        PaletteTarget::NewThreadIn(_) => Icon::Folder,
                        PaletteTarget::Command(_) | PaletteTarget::Appearance(_) => Icon::Arrow,
                    };
                    let guard = match key {
                        PaletteTarget::Command("thread.copyReference") if self.forge_palette => {
                            Some(&mut self.copy_pr)
                        }
                        PaletteTarget::Command("thread.stop") => Some(&mut self.stop),
                        PaletteTarget::Command("thread.settle") => Some(&mut self.settle),
                        PaletteTarget::Command("thread.pin") => Some(&mut self.pin),
                        PaletteTarget::Command("thread.archive") => Some(&mut self.archive),
                        _ => None,
                    };
                    let response = ui
                        .scope_builder(
                            egui::UiBuilder::new().id(("palette-row", visit, key)),
                            |ui| {
                                // Keep the row and keyboard cursor in place when the target expires.
                                if guard.as_ref().is_some_and(|g| !g.listed()) {
                                    ui.disable();
                                }
                                match text {
                                    PaletteLabel::Line(line) => row(ui, icon, line, active),
                                    PaletteLabel::Recent { title, project } => {
                                        recent::thread_row(ui, title, project, active)
                                    }
                                }
                            },
                        )
                        .inner;
                    let visible = ui.clip_rect().contains(response.rect.center());
                    if active && (previous != cursor || reset || (enter && !visible)) {
                        response.scroll_to_me(None);
                    }
                    if !composing
                        && response.is_pointer_button_down_on()
                        && ui.input(|i| i.pointer.primary_pressed())
                    {
                        self.highlighted = Some(key.clone());
                    }
                    let clicked = response.clicked()
                        && response.interact_pointer_pos().is_none_or(|pos| {
                            (active || ui.input(|i| i.pointer.primary_pressed()))
                                && response.rect.contains(pos)
                                && ui.clip_rect().contains(pos)
                        });
                    if matches!(
                        key,
                        PaletteTarget::NewThreadIn(_)
                            | PaletteTarget::Appearance(_)
                            | PaletteTarget::Command(
                                "appearance.cycle" | "filePicker.toggle" | "projectSearch.toggle"
                            )
                    ) && (!activation || reset || !visible || back)
                    {
                        continue;
                    }
                    let picked = !composing && (clicked || (active && enter && visible));
                    if guard.is_some_and(|g| !g.palette_pick(&response, picked)) {
                        continue;
                    }
                    if picked {
                        selected = Some(key.clone());
                    }
                }
            });
        });
        if modal.should_close() {
            selected = None;
            self.palette = false;
        }
        if self.palette
            && !composing
            && back
            && let Some(page) = self.appearance_page.take()
        {
            page.clear(ctx);
            self.query = page.parent;
            self.highlighted = Some(PaletteTarget::Command("appearance.cycle"));
            self.auto_focus = true;
            ctx.request_repaint();
            return None;
        }
        if self.palette && selected == Some(PaletteTarget::Command("appearance.cycle")) {
            self.appearance_page = Some(appearance_menu::Page::new(
                ctx,
                std::mem::take(&mut self.query),
            ));
            self.highlighted = None;
            self.auto_focus = true;
            ctx.request_repaint();
            return None;
        }
        if !self.palette || selected.is_some() {
            if let Some(page) = self.appearance_page.take() {
                page.clear(ctx);
            }
            self.palette = false;
            self.highlighted = None;
        }
        selected
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    use crate::locale::{Language, activate};
    use egui::{Event, ImeEvent, PointerButton, Pos2, RawInput, epaint::Shape};

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    struct Menu {
        ctx: Context,
        visit: PaletteVisit,
        commands: Commands,
        shell: Value,
        second: Pos2,
        chosen: Vec<PaletteTarget>,
        project_offer: Option<egui::Id>,
    }

    impl Menu {
        fn new() -> Self {
            let mut m = Self {
                ctx: Context::default(),
                visit: PaletteVisit {
                    environment: "local".into(),
                    generation: 1,
                    project: "p".into(),
                    thread: "active".into(),
                    clock: (7, 2),
                    archived: false,
                },
                commands: Commands::default(),
                shell: json!({"snapshotSequence":10,"projects":[{"id":"p","workspaceRoot":"/p","title":"Demo"}],"threads":[
                    {"id":"first","projectId":"p","title":"Synthetic"},
                    {"id":"second","projectId":"p","title":"Synthetic"}
                ]}),
                second: Pos2::ZERO,
                chosen: vec![],
                project_offer: None,
            };
            m.commands.open_palette(m.visit.clone(), &m.shell);
            for _ in 0..4 {
                m.frame(vec![]);
            }
            m.frame(vec![Event::Paste("synthetic".into())]);
            for _ in 0..4 {
                m.second = Pos2::ZERO;
                m.frame(vec![]);
            }
            assert_ne!(m.second, Pos2::ZERO);
            m
        }

        fn frame(&mut self, events: Vec<Event>) {
            let output = self.ctx.run(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(1024., 656.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    self.commands.begin_keyboard_frame(ctx, &self.visit.thread);
                    self.commands.ignore_held_escape(ctx);
                    if self.commands.palette
                        && let Some(choice) = self.commands.palette_window(
                            ctx,
                            &self.visit,
                            &Value::Null,
                            &self.shell,
                            self.project_offer,
                            "system",
                        )
                    {
                        self.chosen.push(choice);
                    }
                },
            );
            if self.second == Pos2::ZERO {
                self.second = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.job.text.ends_with("Synthetic") => {
                            Some(t.pos + t.galley.size() * 0.5)
                        }
                        _ => None,
                    })
                    .nth(1)
                    .unwrap_or_default();
            }
        }

        fn action(&mut self, mouse: bool, pressed: bool) {
            if mouse && pressed {
                self.frame(vec![Event::PointerMoved(self.second)]);
            }
            let event = if mouse {
                Event::PointerButton {
                    pos: self.second,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }
            } else {
                key(if pressed { Key::ArrowDown } else { Key::Enter })
            };
            self.frame(vec![event]);
        }

        fn expect_second(&self) {
            assert!(
                matches!(&self.chosen[..],[PaletteTarget::Thread{project,thread,..}] if project=="p" && thread=="second"),
                "{:?}",
                self.chosen
            );
        }
    }

    #[test]
    fn returning_to_the_palette_while_escape_is_down_keeps_its_search_field() {
        let mut m = Menu::new();
        // The file chooser consumed the first press. Return to the parent
        // without synthesizing a key release in between.
        let _ = m.ctx.run(
            RawInput {
                events: vec![key(Key::Escape)],
                ..Default::default()
            },
            |ctx| {
                ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            },
        );
        m.commands.open_palette(m.visit.clone(), &m.shell);
        m.frame(vec![]);
        let field = m.ctx.memory(|memory| memory.focused()).unwrap();
        for _ in 0..3 {
            m.frame(vec![key(Key::Escape)]);
            assert!(m.commands.palette && m.ctx.memory(|memory| memory.has_focus(field)));
        }
        let mut release = key(Key::Escape);
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        m.frame(vec![release]);
        m.frame(vec![Event::Paste("filePicker.toggle".into())]);
        assert_eq!(m.commands.query, "filePicker.toggle");
        assert!(m.chosen.is_empty());
    }

    fn open_modes() -> Menu {
        let mut m = Menu::new();
        m.commands.open_palette(m.visit.clone(), &m.shell);
        m.commands.query = "appearance.cycle".into();
        for _ in 0..6 {
            m.frame(vec![]);
        }
        assert_eq!(
            m.commands.highlighted,
            Some(PaletteTarget::Command("appearance.cycle"))
        );
        m.frame(vec![key(Key::Enter)]);
        assert!(m.commands.appearance_page.is_some() && m.chosen.is_empty());
        assert!(m.commands.query.is_empty());
        // Holding Enter on the old row must not select the first child.
        for _ in 0..4 {
            m.frame(vec![key(Key::Enter)]);
        }
        assert!(m.chosen.is_empty());
        let mut release = key(Key::Enter);
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        m.frame(vec![release]);
        m.frame(vec![]);
        let child = egui::Id::new(("palette-appearance-input", m.ctx.viewport_id()));
        assert!(m.ctx.memory(|f| f.has_focus(child)));
        m
    }

    #[test]
    fn appearance_is_a_submenu_and_requires_an_independent_choice() {
        for (k, expected) in [
            (None, "system"),
            (Some(Key::ArrowDown), "light"),
            (Some(Key::ArrowUp), "dark"),
        ] {
            let mut m = open_modes();
            if let Some(k) = k {
                m.frame(vec![key(k)]);
            }
            m.frame(vec![key(Key::Enter)]);
            assert_eq!(m.chosen, [PaletteTarget::Appearance(expected)]);
            assert!(!m.commands.palette && m.commands.appearance_page.is_none());
        }
    }

    #[test]
    fn appearance_back_and_stale_visits_do_not_apply_the_selected_mode() {
        let mut m = open_modes();
        m.frame(vec![key(Key::Backspace)]);
        m.frame(vec![]);
        assert!(m.commands.palette && m.commands.appearance_page.is_none());
        assert_eq!(m.commands.query, "appearance.cycle");
        assert_eq!(
            m.commands.highlighted,
            Some(PaletteTarget::Command("appearance.cycle"))
        );
        assert!(m.chosen.is_empty());
        for swap in 0..4 {
            let mut m = open_modes();
            match swap {
                0 => m.visit.generation += 1,
                1 => m.shell["snapshotSequence"] = json!(9),
                2 => m.visit.thread = "other".into(),
                _ => m.visit.clock.1 += 1,
            }
            m.frame(vec![key(Key::Enter)]);
            assert!(!m.commands.palette && m.commands.appearance_page.is_none());
            assert!(m.chosen.is_empty());
        }
    }

    #[test]
    fn appearance_choices_have_their_own_filter_and_preserve_the_chosen_mode() {
        for (q, expected) in [("dark", "dark"), ("라이트", "light"), ("시스템", "system")] {
            let mut m = open_modes();
            m.frame(vec![Event::Paste(q.into())]);
            m.frame(vec![]);
            assert_eq!(
                m.commands.highlighted,
                Some(PaletteTarget::Appearance(expected))
            );
            m.frame(vec![key(Key::Enter)]);
            assert_eq!(m.chosen, [PaletteTarget::Appearance(expected)]);
        }
        for mixed in [
            vec![key(Key::Enter), key(Key::ArrowDown)],
            vec![key(Key::Enter), Event::Ime(ImeEvent::Commit("검".into()))],
        ] {
            let mut m = open_modes();
            m.frame(mixed);
            assert!(m.chosen.is_empty() && m.commands.palette);
        }
    }

    #[test]
    fn palette_project_submenu_follows_commands_and_never_falls_back_on_reentry() {
        for withdrawn in [false, true] {
            let mut m = Menu::new();
            m.commands.open_palette(m.visit.clone(), &m.shell);
            let stamp = egui::Id::new("offer");
            m.project_offer = Some(stamp);
            for _ in 0..4 {
                m.frame(vec![]);
            }
            assert_eq!(
                m.commands.highlighted,
                Some(PaletteTarget::Command(COMMANDS[0].0))
            );
            m.commands.highlighted = Some(PaletteTarget::Command(COMMANDS.last().unwrap().0));
            m.frame(vec![key(Key::ArrowDown)]);
            for _ in 0..26 {
                m.frame(vec![]);
            }
            assert_eq!(
                m.commands.highlighted,
                Some(PaletteTarget::NewThreadIn(stamp))
            );
            if withdrawn {
                m.project_offer = None;
                m.frame(vec![]);
                m.project_offer = Some(stamp);
            }
            m.frame(vec![key(Key::Enter)]);
            if withdrawn {
                assert!(m.chosen.is_empty());
            } else {
                assert_eq!(m.chosen, [PaletteTarget::NewThreadIn(stamp)]);
            }
        }
    }

    #[test]
    fn pointer_release_and_enter_bind_to_identity_not_title_or_rank() {
        for mouse in [true, false] {
            for reorder in [false, true] {
                let mut m = Menu::new();
                m.action(mouse, true);
                activate(Language::Korean);
                m.shell["snapshotSequence"] = json!(11);
                if reorder {
                    m.shell["threads"].as_array_mut().unwrap().reverse();
                }
                m.action(mouse, false);
                activate(Language::English);
                if mouse && reorder {
                    assert!(m.chosen.is_empty());
                } else {
                    m.expect_second();
                }
            }
        }
    }

    #[test]
    fn stale_or_ambiguous_targets_never_fall_back_to_another_row() {
        for mouse in [true, false] {
            for change in 0..18 {
                let mut m = Menu::new();
                m.action(mouse, true);
                match change {
                    0 => {
                        m.shell["threads"].as_array_mut().unwrap().pop();
                    }
                    1 => m.shell["threads"][0]["id"] = json!("second"),
                    2 => m.shell["projects"][0]["workspaceRoot"] = json!("/moved"),
                    3 => m.shell["threads"][1]["environmentId"] = json!("remote"),
                    4 => m.shell["projects"][0]["environmentId"] = json!("remote"),
                    5 => m.shell["environmentId"] = json!("remote"),
                    6 => m.shell["threads"][1]["archivedAt"] = json!("archived"),
                    7 => m.shell["threads"][1]["deletedAt"] = json!("deleted"),
                    8 => m.visit.environment = "remote".into(),
                    9 => m.visit.generation += 2,
                    10 => m.visit.clock.1 += 1,
                    11 => m.visit.clock.0 += 1,
                    12 => m.shell["snapshotSequence"] = json!(9),
                    13 => m.visit.archived = true,
                    14 => m.visit.project = "other".into(),
                    15 => m.visit.thread = "other".into(),
                    16 => {
                        let owner = m.shell["projects"][0].clone();
                        m.shell["projects"].as_array_mut().unwrap().push(owner);
                    }
                    _ => m.shell["threads"][1]["projectId"] = json!("other"),
                }
                m.action(mouse, false);
                m.frame(vec![key(Key::Enter)]);
                assert!(m.chosen.is_empty(), "{mouse} {change}: {:?}", m.chosen);
            }
        }
    }

    #[test]
    fn late_return_of_a_removed_result_needs_a_fresh_selection() {
        for mouse in [true, false] {
            let mut m = Menu::new();
            m.action(mouse, true);
            let previous = m.shell["threads"].as_array_mut().unwrap().pop().unwrap();
            m.shell["snapshotSequence"] = json!(11);
            m.frame(vec![]);
            m.shell["threads"].as_array_mut().unwrap().push(previous);
            m.shell["snapshotSequence"] = json!(12);
            m.action(mouse, false);
            assert!(m.chosen.is_empty());
            m.frame(vec![key(Key::ArrowUp)]);
            m.frame(vec![key(Key::Enter)]);
            m.expect_second();
        }
    }

    #[test]
    fn ime_enter_and_cancel_do_not_activate_a_highlighted_command() {
        let mut m = Menu::new();
        m.action(false, true);
        m.frame(vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("한".into())),
            key(Key::Enter),
        ]);
        m.frame(vec![key(Key::Escape)]);
        m.frame(vec![
            Event::Ime(ImeEvent::Commit("한".into())),
            key(Key::Enter),
        ]);
        assert!(m.chosen.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_folder_does_not_steal_new_thread_or_modified_o() {
        check_file_key(Key::O);
    }

    #[test]
    fn save_does_not_steal_settle_or_modified_s() {
        check_file_key(Key::S);
    }

    fn check_file_key(target: Key) {
        let key = |modifiers, pressed, repeat| egui::Event::Key {
            key: target,
            physical_key: None,
            pressed,
            repeat,
            modifiers,
        };
        for cmd in [
            Modifiers::COMMAND | Modifiers::CTRL,
            Modifiers::COMMAND | Modifiers::MAC_CMD,
        ] {
            for extra in [
                Modifiers::ALT,
                Modifiers::SHIFT,
                Modifiers::ALT | Modifiers::SHIFT,
            ] {
                let chord = key(cmd | extra, true, false);
                let mut events = vec![chord.clone(), key(cmd, false, false)];
                assert_eq!(take_file_key(&mut events, target), None);
                assert_eq!(events.len(), 2);
                let mut mixed = vec![key(cmd, true, false), chord.clone()];
                assert_eq!(take_file_key(&mut mixed, target), Some(false));
                assert_eq!(mixed, vec![chord]);
            }
            for repeat in [true, false] {
                let release = key(cmd, false, false);
                let mut events = vec![key(cmd, true, repeat), release.clone()];
                assert_eq!(take_file_key(&mut events, target), Some(!repeat));
                assert_eq!(events, vec![release]);
            }
        }
    }

    #[test]
    fn only_the_visible_permission_anchor_can_consume_the_current_pass() {
        use PermissionAnchor::{Context, Queue};
        let visit = |anchor| PermissionVisit {
            route: PaletteVisit {
                environment: "e".into(),
                project: "p".into(),
                thread: "a".into(),
                generation: 7,
                clock: (2, 3),
                archived: false,
            },
            anchor,
            profile: egui::Id::new("demo"),
        };
        for (owner, other) in [(Context, Queue), (Queue, Context)] {
            let mut pending = Some(PermissionRequest {
                visit: visit(owner),
                pass: 11,
                from_palette: false,
            });
            assert!(!PermissionRequest::claim(
                &mut pending,
                11,
                Some(visit(owner)),
                other
            ));
            assert!(PermissionRequest::claim(
                &mut pending,
                11,
                Some(visit(owner)),
                owner
            ));
            assert!(!PermissionRequest::claim(
                &mut pending,
                11,
                Some(visit(owner)),
                owner
            ));
        }
        let owner = Queue;
        for (pass, current) in [
            (12, Some(visit(owner))),
            (11, None),
            (11, Some(visit(Context))),
            (
                11,
                Some(PermissionVisit {
                    profile: egui::Id::new("changed"),
                    ..visit(owner)
                }),
            ),
            (
                11,
                Some(PermissionVisit {
                    route: PaletteVisit {
                        generation: 9,
                        ..visit(owner).route
                    },
                    ..visit(owner)
                }),
            ),
            (
                11,
                Some(PermissionVisit {
                    route: PaletteVisit {
                        clock: (2, 4),
                        ..visit(owner).route
                    },
                    ..visit(owner)
                }),
            ),
        ] {
            let mut pending = Some(PermissionRequest {
                visit: visit(owner),
                pass: 11,
                from_palette: true,
            });
            assert!(!PermissionRequest::claim(
                &mut pending,
                pass,
                current,
                owner
            ));
            assert!(pending.is_none());
        }
    }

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
    fn explicit_user_queue_owns_enter_even_when_held_or_not_loaded_yet() {
        let mut detail =
            json!({"runs":[{"status":"running"},{"status":"waiting","queueHeld":true}]});
        assert!(!queue_owns_enter(&detail));
        detail["runs"][1] = json!({"status":"queued","userMessageId":"u","queueHeld":true});
        assert!(queue_owns_enter(&detail));
        for field in ["delegatedCompletion", "notification"] {
            detail["messages"] = json!([{"id":"u",field:{}}]);
            assert!(!queue_owns_enter(&detail));
        }
        detail["messages"] = json!([{"id":"u","attachments":[{}]}]);
        assert!(queue_owns_enter(&detail));
        detail["runs"][1]["completedAt"] = json!("done");
        assert!(!queue_owns_enter(&detail));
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
