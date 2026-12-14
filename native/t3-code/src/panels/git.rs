use super::*;
use crate::app::id;
use crate::locale::{message, tr};
use std::collections::BTreeSet;
mod folds;
mod repositories;
mod selected;
pub(crate) use repositories::RepositoryBook;

#[derive(Default)]
pub struct Review {
    pub folders: Value,
    task: Value,
    setup: Value,
    repo: String,
    restoring: bool,
    preview_only: bool,
    branch_picker: bool,
    refs: Value,
    search: String,
    branch_name: String,
    worktree: bool,
    base: String,
    new_branch: String,
    from_origin: bool,
    repos: Option<BTreeSet<String>>,
    tab: u8,
    whitespace: bool,
    side_by_side: bool,
    folds: folds::Folds,
    compare: Value,
    file: String,
    history: Value,
    selected_sha: String,
    turn: u64,
    commit_window: bool,
    action: usize,
    feature: bool,
    excluded: BTreeSet<String>,
    message: String,
    result: Value,
    pending: Option<(&'static str, Value, String)>,
}

fn review_tabs() -> [&'static str; 4] {
    [
        tr("Uncommitted", "미커밋"),
        tr("Changes", "브랜치"),
        tr("Commits", "커밋"),
        tr("Thread", "대화"),
    ]
}

fn git_actions() -> [(&'static str, &'static str); 5] {
    [
        (tr("Commit", "커밋"), "commit"),
        (tr("Commit & push", "커밋 후 푸시"), "commit_push"),
        (
            tr("Commit, push & PR", "커밋 · 푸시 · PR 생성"),
            "commit_push_pr",
        ),
        (tr("Push", "푸시"), "push"),
        (tr("Create PR", "PR 생성"), "create_pr"),
    ]
}

fn short(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.into();
    }
    format!(
        "{}…",
        text.chars()
            .take(limit.saturating_sub(1))
            .collect::<String>()
    )
}

fn patch_line(ui: &mut Ui, line: &str) {
    let color = if line.starts_with('+') {
        success()
    } else if line.starts_with('-') {
        error_color()
    } else if line.starts_with("@@") || line.starts_with("diff ") {
        accent()
    } else {
        text_color()
    };
    ui.add(egui::Label::new(RichText::new(line).monospace().color(color)).extend());
}

impl App {
    pub fn review_root(&self) -> String {
        self.tools.review.checkout(self.cwd(), false)
    }

    fn diff_root(&self) -> String {
        self.tools.review.checkout(self.cwd(), true)
    }

    pub fn scan_workspace(&mut self) {
        // A settings change or new checkpoint can refresh the catalog
        // while a restored preview is open. Don't re-read a stale path.
        if self.tools.panel == Panel::Diff
            && self.tools.review.preview_only
            && self.tools.review.tab != 3
            && !self.resolving_repository()
            && self.can_change_repository()
        {
            self.hold_repository_preview();
        }
        // A new root may not need a task request. Retire the preceding
        // task serial as well so it cannot unblock or delay this lookup.
        self.jobs.forget_folder_reads();
        self.load(
            Job::WorkspaceFolders,
            "workspace.listFolders",
            json!({"projectId":self.project}),
        );
        if self.detail["thread"]["worktreePath"].is_string() {
            self.tools.review.worktree = false;
            self.load(
                Job::TaskFolder,
                "workspace.taskFolder",
                json!({"worktreePath":self.cwd()}),
            );
        } else {
            self.tools.review.task = Value::Null;
        }
    }

    pub fn load_review(&mut self) {
        if self.resolving_repository() {
            return;
        }
        let cwd = self.diff_root();
        if cwd.is_empty() {
            return;
        }
        let r = &self.tools.review;
        let mut request = json!({"cwd":cwd,"ignoreWhitespace":r.whitespace});
        match r.tab {
            0 => request["sourceKind"] = json!("working-tree"),
            1 => request["sourceKind"] = json!("branch-range"),
            2 => {
                if r.selected_sha.is_empty() {
                    self.load(
                        Job::CommitList,
                        "review.getBranchCommits",
                        json!({"cwd":cwd}),
                    );
                    return;
                }
                request["commitSha"] = json!(r.selected_sha);
            }
            _ => {
                let last = rows(&self.detail, "checkpoints")
                    .last()
                    .and_then(|c| c["appRunOrdinal"].as_u64())
                    .unwrap_or(0);
                let turn = r.turn;
                self.load(Job::Diff,if turn==0{"orchestration.getFullThreadDiff"}else{"orchestration.getTurnDiff"},
                    json!({"threadId":self.thread,"fromTurnCount":turn.saturating_sub(1),"toTurnCount":if turn==0{last}else{turn},
                        "ignoreWhitespace":r.whitespace,"cwd":cwd}));
                return;
            }
        }
        self.load(Job::Diff, "review.getDiffPreview", request);
    }

    pub fn show_checkpoint(&mut self, turn: u64) {
        self.tools.review.restoring = false;
        self.tools.review.tab = 3;
        self.tools.review.turn = turn;
        self.tools.review.file.clear();
        self.tools.panel = Panel::Diff;
        self.load_review();
    }

    pub(super) fn receive_diff(&mut self, data: Value) {
        self.tools.diff = if data.get("diff").is_some() {
            let mut source = data;
            let mut combined = s(&source, "diff").to_string();
            for repo in rows(&source, "repositories") {
                combined.push_str(&format!(
                    "\n--- {} ({}) ---\n{}",
                    s(repo, "name"),
                    s(repo, "relativePath"),
                    s(repo, "diff")
                ));
            }
            source["diff"] = json!(combined);
            json!({"sources":[source]})
        } else {
            data
        };
        let file = &self.tools.review.file;
        if !file.is_empty()
            && !rows(&self.tools.diff["sources"][0], "files")
                .iter()
                .any(|row| row["path"] == *file)
        {
            self.tools.review.file.clear();
        }
        self.compare_file();
    }

    fn compare_file(&mut self) {
        let r = &mut self.tools.review;
        r.compare = Value::Null;
        if !r.side_by_side || r.file.is_empty() {
            return;
        }
        let source = &self.tools.diff["sources"][0];
        let Some(file) = rows(source, "files").iter().find(|f| f["path"] == r.file) else {
            return;
        };
        let requested = json!({"sourceKind":source["kind"],"changeType":file["changeType"],"cwd":self.diff_root(),
            "oldPath":file["previousPath"].as_str().unwrap_or(s(file,"path")),"newPath":file["path"],
            "baseRef":source.get("mergeBase").unwrap_or(&source["baseRef"]),"headRef":source["headRef"]});
        self.load(Job::DiffBlob, "review.getDiffFileContents", requested);
    }

    pub(super) fn receive_git(&mut self, job: Job, data: Value) {
        match job {
            Job::WorkspaceFolders => {
                if !data["folders"].is_array() {
                    self.folder_read_failed();
                    return;
                }
                self.tools.review.folders = data;
                self.reconcile_repository();
            }
            Job::TaskFolder => {
                self.tools.review.task = data["taskFolder"].clone();
                self.reconcile_repository();
            }
            Job::ChangeRepo => {
                self.tools.review.task = data;
                self.scan_workspace();
            }
            Job::Setup => self.tools.review.setup = data,
            Job::CommitList => {
                self.tools.review.history = data;
                self.tools.review.selected_sha =
                    s(&self.tools.review.history["commits"][0], "sha").to_string();
                if !self.tools.review.selected_sha.is_empty() {
                    self.load_review();
                } else {
                    self.tools.diff = Value::Null;
                }
            }
            Job::Refs => self.tools.review.refs = data,
            Job::DiffBlob => self.tools.review.compare = data,
            Job::Commit | Job::Branches => {
                if job == Job::Commit {
                    self.tools.review.result = data;
                    self.tools.review.commit_window = false;
                    self.tools.review.message.clear();
                    self.tools.review.excluded.clear();
                } else {
                    self.tools.review.branch_picker = false;
                }
                self.git_refresh();
                self.load_review();
                self.scan_workspace();
            }
            _ => {}
        }
    }

    pub fn workspace_button(&mut self, ui: &mut Ui) {
        let branch = s(&self.git, "refName");
        let r = &self.tools.review;
        let title = if r.worktree {
            tr("New worktree", "새 워크트리")
        } else if branch.is_empty() {
            tr("Local checkout", "로컬")
        } else {
            branch
        };
        if button(ui, Icon::Branch, &short(title, 20), r.worktree)
            .on_hover_text(message!(
                "Choose workspace and branch\n{}",
                "작업 폴더 및 브랜치 선택\n{}",
                self.cwd()
            ))
            .clicked()
        {
            self.show_branches();
        }
        if rows(&self.detail, "runs").last().is_some_and(|r| {
            r["status"] == "running" && r["workspacePreparation"]["type"] == "worktree"
        }) && self.detail["thread"]["worktreePath"].is_null()
        {
            if !self.jobs.busy(Job::Setup) {
                let due = ui.ctx().input(|i| i.time);
                let key = ui.id().with("setup-refresh");
                if ui.data_mut(|d| {
                    let old = d.get_temp::<f64>(key).unwrap_or_default();
                    if due - old < 0.5 {
                        return false;
                    }
                    d.insert_temp(key, due);
                    true
                }) {
                    self.load(
                        Job::Setup,
                        "subscribeWorktreeSetup",
                        json!({"threadId":self.thread}),
                    );
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(500));
            if ui.small_button(tr("Cancel setup", "준비 취소")).clicked() {
                self.load(
                    Job::Mutate,
                    "worktreeSetup.cancel",
                    json!({"threadId":self.thread}),
                );
            }
        }
    }

    pub fn show_branches(&mut self) {
        if self.resolving_repository() {
            return;
        }
        let r = &mut self.tools.review;
        r.branch_picker = true;
        r.search.clear();
        if r.base.is_empty() {
            r.base = self.git["refName"].as_str().unwrap_or("HEAD").to_owned();
        }
        self.load(
            Job::Refs,
            "vcs.listRefs",
            json!({"cwd":self.review_root(),"limit":300}),
        );
        self.scan_workspace();
    }

    pub fn worktree_strategy(&self) -> Option<Value> {
        let r = &self.tools.review;
        if !r.worktree || self.detail["thread"]["worktreePath"].is_string() {
            return None;
        }
        let mut strategy =
            json!({"type":"worktree","baseRef":r.base.trim(),"startFromOrigin":r.from_origin});
        if !r.new_branch.trim().is_empty() {
            strategy["branch"] = json!(r.new_branch.trim());
        }
        if let Some(repos) = &r.repos {
            strategy["repositories"] =
                json!(repos.iter().map(|p| json!({"path":p})).collect::<Vec<_>>());
        }
        Some(strategy)
    }

    fn propose_git(&mut self, method: &'static str, input: Value, label: String) {
        if self.tools.dirty() {
            self.error = Some(
                tr(
                    "Save your changes to the open file first.",
                    "먼저 편집 중인 파일을 저장해 주세요.",
                )
                .into(),
            );
            return;
        }
        self.tools.review.pending = Some((method, input, label));
    }

    pub fn git_windows(&mut self, ctx: &Context) {
        if self.tools.review.branch_picker {
            let mut open = true;
            egui::Window::new(tr("Workspace and branch", "작업 폴더와 브랜치"))
                .id(egui::Id::new("workspace-picker"))
                .collapsible(false)
                .open(&mut open)
                .default_width(430.)
                .anchor(egui::Align2::CENTER_CENTER, vec2(0., 0.))
                .show(ctx, |ui| {
                    self.branches(ui);
                });
            if !open {
                self.tools.review.branch_picker = false;
            }
        }
        if self.tools.review.commit_window {
            let mut open = true;
            egui::Window::new(tr("Git actions", "Git 작업"))
                // Preserve the original title-derived window ID in both languages.
                .id(egui::Id::new("Git 작업"))
                .collapsible(false)
                .open(&mut open)
                .default_width(450.)
                .anchor(egui::Align2::CENTER_CENTER, vec2(0., 0.))
                .show(ctx, |ui| self.commit_form(ui));
            if !open {
                self.tools.review.commit_window = false;
            }
        }
        if let Some((method, input, title)) = self.tools.review.pending.clone() {
            egui::Modal::new(egui::Id::new("git-confirm")).show(ctx, |ui| {
                ui.set_width(375.);
                ui.heading(&title);
                caption(ui, &self.review_root());
                if method == "git.runStackedAction" && input["action"] != "commit" {
                    ui.colored_label(
                        error_color(),
                        tr(
                            "This action may publish changes to the remote repository.",
                            "이 작업은 원격 저장소에 변경 사항을 게시할 수 있습니다.",
                        ),
                    );
                }
                ui.horizontal(|ui| {
                    if ui.button(tr("Cancel", "취소")).clicked() {
                        self.tools.review.pending = None;
                    }
                    if ui.button(tr("Run", "실행")).clicked() {
                        self.tools.review.pending = None;
                        self.load(
                            if method == "git.runStackedAction" {
                                Job::Commit
                            } else {
                                Job::Branches
                            },
                            method,
                            input,
                        );
                    }
                });
            });
        }
    }

    fn branches(&mut self, ui: &mut Ui) {
        let cwd = self.review_root();
        caption(ui, &cwd);
        let running = rows(&self.detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null());
        let checked = self.detail["thread"]["worktreePath"].is_string();
        let mut worktree = self.tools.review.worktree;
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut worktree,
                false,
                if checked {
                    tr("Current worktree", "현재 워크트리")
                } else {
                    tr("Current checkout", "로컬 작업 폴더")
                },
            );
            ui.add_enabled_ui(!checked && !running, |ui| {
                ui.selectable_value(&mut worktree, true, tr("New worktree", "새 워크트리"));
            });
        });
        self.tools.review.worktree = worktree;
        ui.separator();
        if worktree {
            let r = &mut self.tools.review;
            egui::Grid::new("worktree-config")
                .min_col_width(90.)
                .show(ui, |ui| {
                    ui.label(tr("Base branch", "기준 브랜치"));
                    ui.text_edit_singleline(&mut r.base);
                    ui.end_row();
                    ui.label(tr("New branch", "새 브랜치"));
                    ui.add(
                        egui::TextEdit::singleline(&mut r.new_branch)
                            .hint_text(tr("Leave blank to generate a name", "비우면 자동 이름")),
                    );
                    ui.end_row();
                });
            ui.checkbox(
                &mut r.from_origin,
                tr(
                    "Start from remote (origin)",
                    "원격 origin의 최신 커밋에서 시작",
                ),
            );
            let candidates = rows(&r.folders, "folders")
                .iter()
                .filter(|f| f["hasCommits"] == true)
                .collect::<Vec<_>>();
            if !candidates.is_empty() {
                ui.separator();
                caption(ui, tr("Repositories to include", "함께 작업할 저장소"));
                let repos = r.repos.get_or_insert_with(|| {
                    if candidates.len() <= 8 {
                        candidates.iter().map(|f| s(f, "path").to_owned()).collect()
                    } else {
                        BTreeSet::new()
                    }
                });
                egui::ScrollArea::vertical()
                    .max_height(176.)
                    .show(ui, |ui| {
                        for folder in candidates {
                            let path = s(folder, "path");
                            let mut checked = repos.contains(path);
                            if ui
                                .checkbox(&mut checked, s(folder, "name"))
                                .on_hover_text(path)
                                .changed()
                            {
                                if checked {
                                    repos.insert(path.to_owned());
                                } else {
                                    repos.remove(path);
                                }
                            }
                        }
                    });
            }
            caption(
                ui,
                tr(
                    "Your next message will start a new worktree.",
                    "다음 메시지를 전송하면 별도 워크트리에서 시작합니다.",
                ),
            );
            if ui
                .add_enabled(
                    !r.base.trim().is_empty(),
                    egui::Button::new(tr("Apply", "적용")),
                )
                .clicked()
            {
                r.branch_picker = false;
            }
            return;
        }
        if running {
            caption(
                ui,
                tr(
                    "You can't switch branches while a task is in progress.",
                    "작업 중에는 브랜치를 변경할 수 없습니다.",
                ),
            );
        }
        let repo = self.git["isRepo"] == true;
        if !repo {
            if ui
                .button(tr("Initialize Git", "Git 저장소 초기화"))
                .clicked()
            {
                self.propose_git(
                    "vcs.init",
                    json!({"cwd":cwd}),
                    tr(
                        "Initialize Git in this folder?",
                        "이 폴더에서 Git을 시작할까요?",
                    )
                    .into(),
                );
            }
            return;
        }
        if ui
            .add(
                egui::TextEdit::singleline(&mut self.tools.review.search)
                    .hint_text(tr("Search branches…", "브랜치 검색"))
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            self.load(
                Job::Refs,
                "vcs.listRefs",
                json!({"cwd":cwd,"query":self.tools.review.search,"limit":300}),
            );
        }
        let refs = rows(&self.tools.review.refs, "refs").to_vec();
        egui::ScrollArea::vertical()
            .max_height(220.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for item in &refs {
                    let name = s(item, "name");
                    let current = item["current"] == true;
                    let other = item["worktreePath"].is_string() && !current;
                    if ui
                        .add_enabled(
                            !running && !other && !current,
                            egui::Button::selectable(
                                current,
                                format!(
                                    "{}  {name}",
                                    if current {
                                        "✓"
                                    } else if other {
                                        "↗"
                                    } else {
                                        "  "
                                    }
                                ),
                            ),
                        )
                        .on_hover_text(s(item, "worktreePath"))
                        .clicked()
                    {
                        self.propose_git(
                            "vcs.switchRef",
                            json!({"cwd":cwd,"refName":name}),
                            message!("Switch to branch {name}?", "{name} 브랜치로 전환할까요?"),
                        );
                    }
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.tools.review.branch_name)
                    .hint_text(tr("New branch name", "새 브랜치 이름")),
            );
            let name = self.tools.review.branch_name.trim();
            if ui
                .add_enabled(
                    !name.is_empty() && !running,
                    egui::Button::new(tr("Create and switch", "생성 및 전환")),
                )
                .clicked()
            {
                self.propose_git(
                    "vcs.createRef",
                    json!({"cwd":cwd,"refName":name,"switchRef":true}),
                    message!(
                        "Create and switch to branch {name}?",
                        "{name} 브랜치를 만들까요?"
                    ),
                );
            }
        });
        if ui
            .add_enabled(
                !running && self.git["hasUpstream"] == true,
                egui::Button::new(tr("Pull", "원격 변경 가져오기")),
            )
            .clicked()
        {
            self.propose_git(
                "vcs.pull",
                json!({"cwd":cwd}),
                tr(
                    "Pull changes using fast-forward only?",
                    "Fast-forward 방식으로 가져올까요?",
                )
                .into(),
            );
        }
    }

    pub fn open_commit(&mut self) {
        if self.resolving_repository() {
            return;
        }
        self.tools.review.commit_window = true;
        self.tools.review.result = Value::Null;
        self.git_refresh();
        if self.tools.panel != Panel::Diff {
            self.tools.panel = Panel::Diff;
            self.load_review();
        }
    }

    fn commit_form(&mut self, ui: &mut Ui) {
        let cwd = self.review_root();
        let branch = s(&self.git, "refName").to_owned();
        ui.label(RichText::new(&branch).strong());
        caption(ui, &cwd);
        if self.jobs.busy(Job::Commit) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Running Git action…", "Git 작업 진행 중…"));
            });
            return;
        }
        let files = rows(&self.git["workingTree"], "files");
        let r = &mut self.tools.review;
        let actions = git_actions();
        egui::ComboBox::from_id_salt("git-action")
            .selected_text(actions[r.action].0)
            .width(225.)
            .show_ui(ui, |ui| {
                for (index, (label, _)) in actions.iter().enumerate() {
                    ui.selectable_value(&mut r.action, index, *label);
                }
            });
        let commit = r.action < 3;
        let mut selected = Vec::new();
        if commit {
            ui.separator();
            ui.horizontal(|ui| {
                caption(ui, &message!("Files: {}", "파일 {}개", files.len()));
                if ui.small_button(tr("Select all", "전체 선택")).clicked() {
                    r.excluded.clear();
                }
                if ui.small_button(tr("Deselect all", "전체 해제")).clicked() {
                    r.excluded = files.iter().map(|p| s(p, "path").to_string()).collect();
                }
            });
            egui::ScrollArea::vertical()
                .max_height(180.)
                .show(ui, |ui| {
                    for file in files {
                        let path = s(file, "path");
                        let mut checked = !r.excluded.contains(path);
                        if ui.checkbox(&mut checked, path).changed() {
                            if checked {
                                r.excluded.remove(path);
                            } else {
                                r.excluded.insert(path.to_owned());
                            }
                        }
                        if checked {
                            selected.push(path.to_owned());
                        }
                    }
                    if files.is_empty() {
                        caption(
                            ui,
                            tr("No changes to commit.", "커밋할 변경 사항이 없습니다."),
                        );
                    }
                });
            ui.separator();
            ui.add(
                egui::TextEdit::multiline(&mut r.message)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(tr(
                        "Commit message (optional; defaults to file names)",
                        "커밋 메시지 (비우면 파일 이름을 사용)",
                    )),
            );
            ui.checkbox(
                &mut r.feature,
                tr("Commit on new branch", "새 기능 브랜치에서 커밋"),
            );
        }
        let (label, action) = actions[r.action];
        let can_submit =
            (!commit || !selected.is_empty()) && !branch.is_empty() && !self.jobs.busy(Job::Git);
        if ui
            .add_enabled(can_submit, egui::Button::new(label))
            .clicked()
        {
            let input = json!({"action":action,"actionId":id(),"cwd":cwd,"threadId":self.thread,"projectId":self.project,
                "expectedBranch":branch,"featureBranch":commit&&r.feature,"commitMessage":r.message,"filePaths":selected});
            let title = if commit {
                message!(
                    "Files selected: {} · {label}",
                    "선택한 파일 {}개 · {label}",
                    selected.len()
                )
            } else {
                label.to_owned()
            };
            self.propose_git("git.runStackedAction", input, title);
        }
    }

    fn repository_picker(&mut self, ui: &mut Ui) {
        let r = &self.tools.review;
        let folders = rows(&r.folders, "folders");
        if folders.is_empty() {
            return;
        }
        let (options, additional) = r.repositories(
            &self.project,
            self.detail["thread"]["worktreePath"].as_str(),
        );
        let selected = options.iter().find(|item| item.cwd == r.repo);
        let title = s(self.project_row(), "title").to_owned();
        let active = short(
            selected.map(|item| item.name.as_str()).unwrap_or(&title),
            26,
        );
        let source = selected.map(|item| item.source.clone()).unwrap_or_default();
        let mut choice = source.clone();
        let enabled = self.can_select_repository();
        ui.add_enabled_ui(enabled, |ui| {
            egui::ComboBox::from_id_salt("repository")
                .selected_text(active)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, String::new(), &title);
                    for item in options {
                        ui.selectable_value(&mut choice, item.source, item.name)
                            .on_hover_text(item.cwd);
                    }
                    for (name, path) in additional {
                        if ui
                            .button(message!(
                                "+ Add worktree for {name}",
                                "+ {name} 워크트리 추가"
                            ))
                            .clicked()
                        {
                            self.load(
                                Job::ChangeRepo,
                                "workspace.addTaskFolderRepository",
                                json!({"threadId":self.thread,"repositoryPath":path}),
                            );
                            ui.close();
                        }
                    }
                });
        });
        if choice != source {
            self.choose_repository(choice);
        }
    }

    pub(super) fn diff(&mut self, ui: &mut Ui) {
        if self.resolving_repository() {
            ui.spinner();
            caption(ui, tr("Loading repositories…", "저장소 목록 확인 중…"));
            return;
        }
        self.repository_picker(ui);
        if self.tools.review.preview_only {
            if self.tools.review.tab == 3 {
                caption(
                    ui,
                    tr(
                        "Thread changes cover the entire workspace.",
                        "대화 변경 사항은 전체 작업 폴더 기준입니다.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr(
                        "Previewing changes in the saved repository only.",
                        "저장된 저장소의 변경 사항만 보고 있습니다.",
                    ),
                );
            }
            if ui
                .add_enabled(
                    self.can_select_repository(),
                    egui::Button::new(tr("Use for Git actions", "Git 작업 대상으로 선택")),
                )
                .clicked()
                && let Some(source) = self.preview_source()
            {
                self.choose_repository(source);
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                let title = s(&self.git, "refName");
                if button(
                    ui,
                    Icon::Branch,
                    &short(
                        if title.is_empty() {
                            tr("Local checkout", "로컬")
                        } else {
                            title
                        },
                        19,
                    ),
                    false,
                )
                .clicked()
                {
                    self.show_branches();
                }
                if self.git["isRepo"] == true
                    && ui.small_button(tr("Git actions", "Git 작업")).clicked()
                {
                    self.open_commit();
                }
                if self.jobs.busy(Job::Commit) || self.jobs.busy(Job::Branches) {
                    ui.spinner();
                }
            });
        }
        if let Some(message) = self.tools.review.result["toast"]["title"].as_str() {
            ui.horizontal_wrapped(|ui| {
                chip(ui, message, success());
                if let Some(url) = self.tools.review.result["pr"]["url"].as_str() {
                    ui.hyperlink_to(tr("Open PR", "열기"), url);
                }
            });
        }
        let mut tab = self.tools.review.tab;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding.x = 6.;
            ui.spacing_mut().item_spacing.x = 3.;
            for (index, label) in review_tabs().iter().enumerate() {
                ui.selectable_value(&mut tab, index as u8, *label);
            }
        });
        if tab != self.tools.review.tab {
            let r = &mut self.tools.review;
            r.tab = tab;
            r.file.clear();
            r.selected_sha.clear();
            r.turn = 0;
            self.tools.diff = Value::Null;
            self.load_review();
        }
        if tab == 2 && !self.jobs.busy(Job::CommitList) {
            let r = &mut self.tools.review;
            let mut sha = r.selected_sha.clone();
            let commits = rows(&r.history, "commits");
            if commits.is_empty() {
                caption(
                    ui,
                    tr(
                        "No commits since the base branch.",
                        "기준 브랜치 이후의 커밋이 없습니다.",
                    ),
                );
                return;
            }
            let subject = commits
                .iter()
                .find(|c| c["sha"] == sha)
                .map(|c| s(c, "subject"))
                .unwrap_or_default();
            egui::ComboBox::from_id_salt("commits")
                .selected_text(short(subject, 30))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for commit in commits {
                        let value = s(commit, "sha");
                        ui.selectable_value(
                            &mut sha,
                            value.to_owned(),
                            format!("{}  {}", short(value, 8), short(s(commit, "subject"), 44)),
                        );
                    }
                });
            if r.selected_sha != sha {
                r.selected_sha = sha;
                r.file.clear();
                self.load_review();
            }
        }
        if tab == 3 {
            let mut turn = self.tools.review.turn;
            let title = if turn == 0 {
                tr("Entire thread", "대화 전체").to_owned()
            } else {
                message!("Turn {turn}", "{turn}번째 작업")
            };
            egui::ComboBox::from_id_salt("turn")
                .selected_text(title)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut turn, 0, tr("Entire thread", "대화 전체"));
                    for cp in rows(&self.detail, "checkpoints").iter().rev() {
                        if let Some(n) = cp["appRunOrdinal"].as_u64()
                            && s(cp, "scopeId").starts_with("root:")
                        {
                            ui.selectable_value(&mut turn, n, message!("Turn {n}", "{n}번째 작업"));
                        }
                    }
                });
            if turn != self.tools.review.turn {
                self.show_checkpoint(turn);
            }
        }
        if self.jobs.busy(Job::Diff) || self.jobs.busy(Job::CommitList) {
            ui.spinner();
            return;
        }
        let source = &self.tools.diff["sources"][0];
        let files = rows(source, "files");
        if !files.is_empty() {
            let mut file = self.tools.review.file.clone();
            let title = if file.is_empty() {
                message!("All files ({})", "전체 파일 ({})", files.len())
            } else {
                short(&file, 32)
            };
            egui::ComboBox::from_id_salt("changed-path")
                .selected_text(title)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut file, String::new(), tr("All files", "전체 파일"));
                    for f in files {
                        ui.selectable_value(
                            &mut file,
                            s(f, "path").to_owned(),
                            format!("{}  +{}  −{}", s(f, "path"), f["additions"], f["deletions"]),
                        );
                    }
                });
            if file != self.tools.review.file {
                self.tools.review.file = file;
                self.compare_file();
            }
        }
        let mut reload = false;
        let mut compare = false;
        ui.horizontal_wrapped(|ui| {
            let r = &mut self.tools.review;
            reload = ui
                .checkbox(
                    &mut r.whitespace,
                    tr("Hide whitespace changes", "공백 무시"),
                )
                .changed();
            if !r.file.is_empty() {
                compare = ui
                    .checkbox(&mut r.side_by_side, tr("Side by side", "나란히"))
                    .changed();
            }
        });
        if reload {
            self.load_review();
            return;
        }
        if compare {
            self.compare_file();
        }
        let source = &self.tools.diff["sources"][0];
        let r = &self.tools.review;
        if r.side_by_side && !r.file.is_empty() {
            if self.jobs.busy(Job::DiffBlob) {
                ui.spinner();
                return;
            }
            ui.columns(2, |columns| {
                for (col, (label, field)) in columns.iter_mut().zip([
                    (tr("Before", "이전"), "oldContents"),
                    (tr("After", "이후"), "newContents"),
                ]) {
                    caption(col, label);
                    egui::ScrollArea::both()
                        .id_salt(field)
                        .auto_shrink([false, false])
                        .show(col, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(s(&r.compare, field)).monospace())
                                    .extend(),
                            );
                        });
                }
            });
            return;
        }
        let patch = s(source, "diff");
        if patch.is_empty() && r.file.is_empty() {
            caption(
                ui,
                if tab == 0 {
                    tr(
                        "No uncommitted changes.",
                        "커밋되지 않은 변경 사항이 없습니다.",
                    )
                } else {
                    tr(
                        "No net changes in this selection.",
                        "선택한 범위에 변경 사항이 없습니다.",
                    )
                },
            );
            return;
        }
        if source["truncated"] == true && r.file.is_empty() {
            ui.colored_label(
                error_color(),
                tr(
                    "This patch is too large to show in full.",
                    "패치가 너무 커서 일부만 표시합니다.",
                ),
            );
        }
        let (lines, added, removed) = if r.file.is_empty() {
            let lines: Vec<_> = patch.lines().collect();
            let added = lines
                .iter()
                .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
                .count() as u64;
            let removed = lines
                .iter()
                .filter(|l| l.starts_with('-') && !l.starts_with("---"))
                .count() as u64;
            (lines, added, removed)
        } else if let Some(section) = selected::lines(&self.tools.diff, r, &self.diff_root()) {
            section
        } else {
            caption(
                ui,
                tr(
                    "Can’t verify the full patch for this file. Select All files to review the available changes.",
                    "이 파일의 전체 패치를 확인할 수 없습니다. 전체 파일을 선택해 수신한 변경 사항을 확인하세요.",
                ),
            );
            return;
        };
        let fold_scope = folds::scope(self);
        let copy_label = if fold_scope.is_some()
            && self.settings.prefs.diff_hide_test_files
            && rows(source, "files")
                .iter()
                .any(|f| folds::test_file(s(f, "path")))
        {
            tr("Copy full patch", "전체 패치 복사")
        } else {
            tr("Copy patch", "패치 복사")
        };
        ui.horizontal_wrapped(|ui| {
            chip(ui, &format!("+{added}"), success());
            chip(ui, &format!("−{removed}"), error_color());
            if ui.small_button(copy_label).clicked() {
                ui.ctx().copy_text(lines.join("\n") + "\n");
            }
        });
        let height = ui.text_style_height(&egui::TextStyle::Monospace);
        ui.spacing_mut().item_spacing.y = 1.;
        if let Some(scope) = fold_scope
            && self.tools.review.folds.show(
                ui,
                scope,
                rows(source, "files"),
                &lines,
                height,
                &mut self.settings.prefs,
            )
        {
            return;
        }
        egui::ScrollArea::both()
            .id_salt(("patch", tab, &self.tools.review.file))
            .auto_shrink([false, false])
            .show_rows(ui, height, lines.len(), |ui, range| {
                for &line in &lines[range] {
                    patch_line(ui, line);
                }
            });
    }
}

#[cfg(feature = "smoke")]
impl Review {
    pub fn close_commit(&mut self) {
        self.commit_window = false;
    }
    pub fn close_branches(&mut self) {
        self.branch_picker = false;
    }
}
impl Review {
    pub(crate) fn dialog_open(&self) -> bool {
        self.branch_picker || self.commit_window || self.pending.is_some()
    }
    pub fn default_worktree(&mut self) {
        self.worktree = true;
        self.base = "HEAD".to_owned();
    }
}
