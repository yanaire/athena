use crate::{
    jobs::{Job, Jobs, Reply},
    panels::{Panel, Tools},
    theme::*,
};
use egui::{Context, Frame, Ui, vec2};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use t3_server::Workspace;
use uuid::Uuid;

mod attachment_receipt;
mod create_navigation;
#[cfg(test)]
mod create_navigation_tests;
mod permission_sync;
mod rename;
mod window_drafts;

pub(crate) struct ThreadTarget<'a> {
    pub(crate) env: &'a str,
    pub(crate) project: &'a str,
    pub(crate) thread: &'a str,
    pub(crate) generation: u64,
    pub(crate) shell: &'a Value,
    pub(crate) detail: &'a Value,
    pub(crate) row: &'a Value,
}

// A stale search row is not authoritative. Require the current shell and
// detail to agree as well. A native shell can omit the environment field.
impl ThreadTarget<'_> {
    fn live(&self, row: &Value) -> bool {
        row["deletedAt"].is_null()
            && row["archivedAt"].is_null()
            && row.get("environmentId").is_none_or(|id| id == self.env)
    }

    pub(crate) fn resolve_project(&self) -> Option<&Value> {
        if [self.env, self.project].iter().any(|s| s.trim().is_empty()) || !self.live(self.shell) {
            return None;
        }
        let mut projects = rows(self.shell, "projects")
            .iter()
            .filter(|p| p["id"] == self.project);
        let project = projects.next()?;
        if projects.next().is_some()
            || !self.live(project)
            || s(project, "workspaceRoot").trim().is_empty()
        {
            return None;
        }
        Some(project)
    }

    pub(crate) fn resolve(&self) -> Option<&Value> {
        let project = self.resolve_project()?;
        if self.thread.trim().is_empty() || !self.live(self.detail) {
            return None;
        }
        let mut threads = rows(self.shell, "threads")
            .iter()
            .filter(|t| t["id"] == self.thread);
        let current = threads.next()?;
        if threads.next().is_some()
            || self.row["updatedAt"] != current["updatedAt"]
            || ![self.row, current, &self.detail["thread"]]
                .into_iter()
                .all(|t| t["id"] == self.thread && t["projectId"] == self.project && self.live(t))
        {
            return None;
        }
        Some(project)
    }
}

pub fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
pub fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub(crate) fn title_of(row: &Value) -> &str {
    match s(row, "title") {
        "" if row.is_object() => crate::locale::tr("New thread", "새 대화"),
        value => value,
    }
}
pub fn id() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Draft {
    pub text: String,
    pub attachments: Vec<Value>,
}

pub struct App {
    #[cfg(target_os = "macos")]
    shutdown: std::rc::Rc<crate::shutdown::Shutdown>,
    pub inbox: crate::inbox::Inbox,
    pub pages: crate::chat::Pages,
    pub guest: crate::chat::Guest,
    pub voice: crate::voice::Voice,
    pub jobs: Jobs,
    pub forge: crate::forge::Forge,
    pub generation: u64,
    /// Ephemeral layout only. The server still owns every thread.
    pub(crate) fresh_composer: bool,
    attachment_receipt: attachment_receipt::Pending,
    pub project: String,
    pub thread: String,
    pub shell: Value,
    pub detail: Value,
    pub config: Value,
    pub git: Value,
    pub diff_repositories: crate::panels::RepositoryBook,
    pub tools: Tools,
    pub error: Option<String>,
    pub draft: Draft,
    pub queue: crate::chat::Queue,
    pub drafts: HashMap<String, Draft>,
    pub sending: Option<(String, Draft)>,
    pub provider: String,
    pub model: String,
    pub options: Value,
    pub runtime: String,
    pub plan: bool,
    pub focus: bool,
    pub suggestions: crate::suggestion::Suggestions,
    pub query: String,
    pub results: Value,
    pub last_git: Instant,
    pub pending_sync: bool,
    permission_write: Option<permission_sync::PermissionWrite>,
    pub logo: egui::TextureHandle,
    pub reply: crate::chat::Answers,
    pub related: crate::chat::Related,
    pub moving: Option<crate::chat::MoveDialog>,
    pub rewind: Option<crate::chat::Rewind>,
    pub stash_open: bool,
    pub rename: Option<rename::Rename>,
    pub archived: bool,
    archive_changed_through: u64,
    pending_create: Option<create_navigation::Ticket>,
    pub commands: crate::commands::Commands,
    pub settings: crate::settings::Settings,
    pub saved: Value,
    pub last_save: Instant,
    pub hidden: bool,
    #[cfg(feature = "smoke")]
    pub smoke: Option<crate::smoke::Smoke>,
}

impl App {
    pub fn new(
        ctx: &Context,
        workspace: Workspace,
        handle: tokio::runtime::Handle,
        #[cfg(target_os = "macos")] shutdown: std::rc::Rc<crate::shutdown::Shutdown>,
    ) -> Self {
        setup(ctx);

        let initial = workspace.initial();
        let saved = workspace.window_state().unwrap_or_default();
        let mut settings = crate::settings::Settings::new(&saved);
        settings.apply(ctx);
        let mut drafts = window_drafts::restore(&saved["drafts"]);
        let draft = drafts
            .remove(s(&initial, "bootstrapThreadId"))
            .unwrap_or_default();
        let logo = crate::mark::icon();
        let logo = ctx.load_texture(
            "t3code",
            egui::ColorImage::from_rgba_unmultiplied(
                [logo.width as _, logo.height as _],
                &logo.rgba,
            ),
            Default::default(),
        );
        let mut app = Self {
            #[cfg(target_os = "macos")]
            shutdown,
            inbox: Default::default(),
            pages: Default::default(),
            forge: crate::forge::Forge::from_window(&saved),
            jobs: Jobs::new(ctx, workspace, handle),
            generation: 1,
            fresh_composer: window_drafts::created_for_window(&initial, &saved),
            attachment_receipt: Default::default(),
            thread: s(&initial, "bootstrapThreadId").to_owned(),
            project: s(&initial, "bootstrapProjectId").to_owned(),
            shell: Value::Null,
            detail: Value::Null,
            config: Value::Null,
            git: Value::Null,
            diff_repositories: crate::panels::RepositoryBook::from_window(&saved),
            tools: Tools::default(),
            error: None,
            draft,
            drafts,
            sending: None,
            queue: Default::default(),
            provider: String::new(),
            model: String::new(),
            options: json!({}),
            runtime: "approval-required".into(),
            plan: false,
            focus: true,
            suggestions: Default::default(),
            voice: Default::default(),
            guest: Default::default(),
            query: String::new(),
            results: Value::Null,
            last_git: Instant::now(),
            pending_sync: false,
            permission_write: None,
            logo,
            reply: Default::default(),
            related: Default::default(),
            moving: None,
            rewind: None,
            stash_open: false,
            rename: None,
            archived: false,
            archive_changed_through: 0,
            pending_create: None,
            commands: Default::default(),
            hidden: saved["hidden"] == true,
            settings,
            saved,
            last_save: Instant::now(),
            #[cfg(feature = "smoke")]
            smoke: None,
        };
        app.load(Job::Config, "server.getConfig", json!({}));
        app.refresh();
        app
    }

    fn remember(&mut self) {
        self.last_save = Instant::now();
        if self.shell.is_null() {
            return;
        }
        let mut drafts = self.drafts.clone();
        drafts.insert(self.thread.clone(), self.draft.clone());
        if let Some((thread, sending)) = &self.sending {
            let unsent = drafts.entry(thread.clone()).or_default();
            unsent.text.insert_str(0, &sending.text);
            unsent
                .attachments
                .extend(sending.attachments.iter().cloned());
        }
        drafts.retain(|_, draft| !draft.text.is_empty() || !draft.attachments.is_empty());
        let mut state = json!({"drafts":drafts,"diffRepositories":self.diff_repositories,"forgeDrafts":self.forge.draft_book(),"cwd":self.project_row()["workspaceRoot"],"thread":self.thread,"hidden":self.hidden,"preferences":self.settings.prefs});
        window_drafts::preserve_unreadable(&self.saved["drafts"], &mut state["drafts"]);
        if self.generation == 1
            && self.thread.is_empty()
            && self
                .jobs
                .workspace
                .retain_deferred_selection(&self.project, &self.saved)
        {
            state["thread"] = self.saved["thread"].clone();
        }
        if state != self.saved {
            match self.jobs.workspace.save_window_state(state.clone()) {
                Ok(()) => self.saved = state,
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    pub(crate) fn command_target(&self) -> Option<ThreadTarget<'_>> {
        if self.archived || self.jobs.busy(Job::Handoff) || self.jobs.busy(Job::MoveThread) {
            return None;
        }
        Some(ThreadTarget {
            env: s(&self.config["environment"], "environmentId"),
            project: &self.project,
            thread: &self.thread,
            generation: self.generation,
            shell: &self.shell,
            detail: &self.detail,
            row: rows(&self.shell, "threads")
                .iter()
                .find(|r| r["id"] == self.thread)?,
        })
    }

    pub fn load(&mut self, job: Job, method: &'static str, input: Value) {
        if job == Job::Read {
            self.begin_file_read(&input);
        }
        let attachment = if job == Job::Attachment {
            if self.jobs.busy(job) {
                return;
            }
            let Some(visit) = self.attachment_visit() else {
                self.attachment_changed();
                return;
            };
            Some(visit)
        } else {
            None
        };
        self.jobs.submit(job, self.generation, method, input);
        if let Some(owner) = attachment {
            self.attachment_receipt.bind(self.jobs.last_issued(), owner);
        }
        self.observe_draft_job(job);
    }

    pub fn command(&mut self, job: Job, mut fields: Value) {
        fields["threadId"] = json!(self.thread);
        fields["commandId"] = json!(id());
        if job == Job::Send {
            self.bind_send_new(&fields);
        }
        self.load(job, "orchestration.dispatchCommand", fields);
    }

    fn refresh(&mut self) {
        self.pending_sync = false;
        self.refresh_side();
        if self.settings.visible && self.settings.tab == 8 {
            self.refresh_flows(false);
        }
        if self.settings.visible && self.settings.tab == 7 {
            self.refresh_tasks();
        }
        self.load(
            Job::Shell,
            if self.archived {
                "orchestration.getArchivedShellSnapshot"
            } else {
                "orchestration.subscribeShell"
            },
            json!({}),
        );
        if !self.thread.is_empty() {
            self.load(
                Job::Thread,
                "orchestration.getThreadProjection",
                json!({"threadId":self.thread}),
            );
        }
    }

    pub fn project_row(&self) -> &Value {
        rows(&self.shell, "projects")
            .iter()
            .find(|p| p["id"] == self.project)
            .unwrap_or(&Value::Null)
    }

    pub fn cwd(&self) -> String {
        self.detail["thread"]["worktreePath"]
            .as_str()
            .unwrap_or_else(|| s(self.project_row(), "workspaceRoot"))
            .to_owned()
    }

    pub fn switch(&mut self, project: String, thread: String) {
        if self.jobs.busy(Job::Rewind) {
            return;
        }
        self.moving = None;
        self.rewind = None;
        self.stash_open = false;
        self.guest = Default::default();
        if self.tools.dirty() {
            self.error = Some(
                crate::locale::tr(
                    "Save or discard your file changes before switching threads.",
                    "편집 중인 파일을 저장하거나 변경 내용을 취소해 주세요.",
                )
                .into(),
            );
            return;
        }
        self.park_draft_mark(&thread);
        self.close_forge();
        self.voice.leave_thread();
        self.settings.accounts.reset_thread();
        self.reset_agent_tools();
        if !self.commands.history_move && thread != self.thread {
            self.commands
                .back
                .push((self.project.clone(), self.thread.clone()));
            self.commands.forward.clear();
            if self.commands.back.len() > 100 {
                self.commands.back.remove(0);
            }
        }
        self.drafts
            .insert(self.thread.clone(), std::mem::take(&mut self.draft));
        self.commands.recall = Default::default();
        self.draft = self.drafts.remove(&thread).unwrap_or_default();
        self.settings.park_project();
        let tools = self.tools_after_switch();
        self.generation += 1;
        self.attachment_receipt = Default::default();
        self.fresh_composer = false;
        self.commands.picker.reset();
        self.commands.paths = Default::default();
        self.inbox.switched();
        self.project = project;
        self.thread = thread;
        self.detail = Value::Null;
        self.queue = Default::default();
        self.git = Value::Null;
        self.tools = tools;
        self.error = None;
        self.rename = None;
        self.reply = Default::default();
        self.related = Default::default();
        self.focus = true;
        self.provider.clear();
        self.model.clear();
        self.options = json!({});
        self.runtime = "approval-required".into();
        self.plan = false;
        self.refresh();
    }

    pub fn create(&mut self, project: String) {
        self.create_in(
            project,
            json!({"type":"root"}),
            crate::locale::tr("New thread", "새 대화"),
        );
    }
    pub fn create_in(&mut self, project: String, strategy: Value, title: &str) {
        if self.tools.dirty() {
            self.error = Some(
                crate::locale::tr(
                    "Save the file before creating a new thread.",
                    "파일을 먼저 저장해 주세요.",
                )
                .into(),
            );
            return;
        }
        if self.jobs.busy(Job::Create) {
            return;
        }
        let clock = self.jobs.provider_clock();
        let Some(selection) = self.new_thread_selection(&project) else {
            self.error = Some(
                crate::locale::tr(
                    "No available model could be verified for this project. Check the provider and try again.",
                    "이 프로젝트에 쓸 모델을 확인할 수 없습니다. 제공자 설정을 확인하고 다시 시도해 주세요.",
                ).into(),
            );
            return;
        };
        let thread = id();
        self.load(Job::Create,"orchestration.launchThread",json!({"commandId":id(),"threadId":thread,"projectId":project,
            "creationSource":"web","title":title,"modelSelection":selection,
            "runtimeMode":self.config["settings"]["defaultRuntimeMode"].as_str().unwrap_or("approval-required"),"interactionMode":"default","workspaceStrategy":strategy}));
        self.pending_create = Some(create_navigation::Ticket::issued(
            self, project, thread, clock,
        ));
    }

    pub fn open(&mut self, path: PathBuf) {
        self.load(Job::Open, "", json!(path));
    }

    pub fn git_refresh(&mut self) {
        self.last_git = Instant::now();
        if self.resolving_repository() {
            return;
        }
        let cwd = self.review_root();
        if !cwd.is_empty() {
            self.load(Job::Git, "vcs.refreshStatus", json!({"cwd":cwd}));
        }
    }

    pub(crate) fn archive_visit_active(&self, serial: u64) -> bool {
        !self.archived && serial > self.archive_changed_through
    }

    fn superseded(reply: &Reply, generation: u64, archive_changed_through: u64) -> bool {
        (reply.generation != generation && !matches!(reply.job, Job::Config | Job::Open))
            || (reply.job == Job::Create && reply.serial <= archive_changed_through)
    }

    fn receive(&mut self, reply: Reply) {
        let job = reply.job;
        if job == Job::FilePicker {
            self.file_picker_response(reply);
            return;
        }
        if job == Job::ModelFavorite {
            self.favorite_reply(reply, self.archive_changed_through);
            return;
        }
        if job == Job::ApplyPermission {
            self.permission_reply(reply);
            return;
        }
        if let Job::Forge(task) = job {
            self.receive_forge(task, reply.generation, reply.result);
            return;
        }
        if job == Job::Send {
            let action = self.commands.after_send.take();
            let advance = self.commands.advance.take();
            let launch = self.confirm_send_new(&reply, self.archive_changed_through);
            let sequence = reply
                .result
                .as_ref()
                .ok()
                .and_then(|r| r["sequence"].as_u64());
            let success = reply.result.is_ok();
            if let Some((thread, draft)) = self.sending.take()
                && let Err(error) = reply.result
            {
                let target = if thread == self.thread {
                    &mut self.draft
                } else {
                    self.drafts.entry(thread).or_default()
                };
                target.text.insert_str(0, &draft.text);
                target.attachments.extend(draft.attachments);
                self.error = Some(error);
            }
            if success && reply.generation == self.generation {
                self.fresh_composer = false;
                self.queue.reset_dispatch();
                match action.as_deref() {
                    Some("composer.sendAndNewThread") => self.commands.send_new = launch,
                    Some("composer.sendAndNextThread") => {
                        if let Some((serial, plan)) = advance
                            && reply.serial == serial
                            && serial > self.archive_changed_through
                            && let Some(confirmed) = plan.confirm(sequence)
                        {
                            self.commands.advance = Some((serial, confirmed));
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        if matches!(
            job,
            Job::RelayInfo | Job::RelayClient | Job::RelayAction | Job::RelayLogin
        ) {
            self.receive_connect(job, reply.result);
            return;
        }
        if job == Job::Peer {
            self.peer_reply(reply.result);
            return;
        }
        if matches!(job, Job::Connections | Job::Access) {
            self.receive_access(job, reply.result);
            return;
        }
        if let Job::Registry(op) = job {
            self.registry_result(op, reply.serial, reply.result);
            return;
        }
        if job == Job::SideSend {
            self.sent_side(reply.result);
            return;
        }
        if Self::superseded(&reply, self.generation, self.archive_changed_through) {
            if job == Job::Create {
                self.discard_create();
            }
            return;
        }
        if job == Job::Attachment && !self.accept_attachment(reply.serial) {
            self.attachment_changed();
            return;
        }
        if job == Job::ComposerPath {
            self.path_reply(reply.serial, reply.result.as_ref().ok());
            return;
        }
        // Consume diagnostic errors here: never route raw CLI output to the
        // app-wide error banner, or a scoped row into the model picker.
        if matches!(job, Job::CheckCodex(_)) {
            self.settings.codex_check.finish(
                &self.config,
                self.generation,
                self.jobs.provider_clock(),
                reply.result,
            );
            return;
        }
        if let Job::Device(op) = job {
            self.device_reply(op, reply.result);
            return;
        }
        if matches!(job, Job::MoveOptions | Job::Handoff) {
            self.receive_move(job, reply.result);
            return;
        }
        if matches!(
            job,
            Job::Layout | Job::Scan | Job::GrantFolder | Job::UpdateProject | Job::MoveThread
        ) && !self.accepts_project_reply(job, reply.serial, reply.result.as_ref().ok())
        {
            return;
        }
        if matches!(job, Job::Bindings | Job::NewProject) {
            self.receive_form_reply(reply, self.archive_changed_through);
            return;
        }
        // Neither a hit nor an error from a previous search belongs in the archive.
        if job == Job::Search
            && (self.archived
                || self.query.trim().is_empty()
                || reply.serial <= self.archive_changed_through)
        {
            return;
        }
        let data = match reply.result {
            Ok(data) => data,
            Err(error) => {
                if job == Job::Search {
                    self.fail_search_notice(reply.serial);
                }
                self.finish_file_error(job);
                if job == Job::Guest {
                    self.guest_failed(&error);
                    return;
                }
                if matches!(
                    job,
                    Job::CheckProviders
                        | Job::UsageSettings
                        | Job::UseReset
                        | Job::CodexFeedback
                        | Job::ModeLimits
                ) {
                    self.account_error(job, error);
                    return;
                }
                if matches!(job, Job::ProviderSignIn | Job::ProviderInstall) {
                    self.setup_error(error);
                    return;
                }
                if matches!(job, Job::GeneratorList | Job::GeneratorSave) {
                    self.generator_error(error);
                    return;
                }
                if let Job::Agent(op) = job {
                    self.agent_error(op, error);
                    return;
                }
                if job == Job::Create {
                    self.discard_create();
                }
                if job == Job::Fork {
                    self.related.cancel_pending();
                }
                if matches!(job, Job::WorkspaceFolders | Job::TaskFolder)
                    || self.resolving_repository()
                        && matches!(job, Job::Shell | Job::Thread | Job::Config)
                {
                    self.folder_read_failed();
                }
                if matches!(job, Job::Commit | Job::Branches) {
                    self.git_refresh();
                    self.load_review();
                }
                if job != Job::Git {
                    self.error = Some(error);
                }
                if job == Job::PtyRead {
                    self.tools.terminals = Default::default();
                }
                return;
            }
        };
        self.observe_device_config(job, &data);
        self.observe_agent_config(job, &data);
        match job {
            Job::MoveOptions
            | Job::Handoff
            | Job::Registry(_)
            | Job::Connections
            | Job::Access
            | Job::Peer
            | Job::RelayInfo
            | Job::RelayClient
            | Job::RelayAction
            | Job::RelayLogin => unreachable!(),
            Job::ProviderSignIn | Job::ProviderInstall => self.receive_provider_setup(job, data),
            Job::Agent(op) => self.receive_agent_tools(op, data),
            Job::GeneratorList | Job::GeneratorSave => self.receive_generator(job, data),
            Job::Sessions | Job::ImportHistory => self.receive_sessions(job, data),
            Job::Focus => {
                self.archived = false;
                self.settings.visible = false;
                self.switch(
                    s(&data["thread"], "projectId").into(),
                    s(&data["thread"], "id").into(),
                );
            }
            Job::Flows
            | Job::FlowDetail
            | Job::FlowAction
            | Job::Definitions
            | Job::DefinitionAction
            | Job::FlowHooks
            | Job::FlowStore => self.receive_flows(job, data),
            Job::Scheduled
            | Job::TaskAction
            | Job::Deliveries
            | Job::Delivery
            | Job::HookListener => self.receive_tasks(job, data),
            Job::Rewind => self.did_rewind(),
            Job::Side | Job::Fork => self.receive_fork(job, data),
            Job::Visit => {}
            Job::Shell => {
                self.shell = if data["kind"] == "snapshot" {
                    data["snapshot"].clone()
                } else {
                    data
                };
                self.inbox.observe(&self.shell, self.archived);
                self.reconcile_repository();
                if self.git.is_null() {
                    self.git_refresh();
                }
            }
            Job::Thread => {
                self.mode_observed(reply.serial, &data["thread"]);
                let first = self.detail.is_null();
                if first
                    || self.detail["thread"]["modelSelection"] != data["thread"]["modelSelection"]
                {
                    self.provider = s(&data["thread"]["modelSelection"], "instanceId").to_owned();
                    self.model = s(&data["thread"]["modelSelection"], "model").to_owned();
                    self.options = data["thread"]["modelSelection"]
                        .get("options")
                        .filter(|o| o.is_object())
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                }
                if first || self.detail["thread"]["runtimeMode"] != data["thread"]["runtimeMode"] {
                    self.runtime = s(&data["thread"], "runtimeMode").to_owned();
                }
                if first
                    || self.detail["thread"]["interactionMode"] != data["thread"]["interactionMode"]
                {
                    self.plan = data["thread"]["interactionMode"] == "plan";
                }
                let changed_checkout =
                    self.detail["thread"]["worktreePath"] != data["thread"]["worktreePath"];
                let refresh = changed_checkout || self.detail["checkpoints"] != data["checkpoints"];
                let mode_changed = first
                    || self.detail["thread"]["modelSelection"]["instanceId"]
                        != data["thread"]["modelSelection"]["instanceId"];
                self.detail = data;
                if mode_changed || refresh {
                    self.check_modes();
                }
                if first || refresh {
                    let moved = changed_checkout && !first;
                    if moved {
                        self.invalidate_checkout();
                    }
                    if !moved || self.tools.panel != Panel::Diff || !self.begin_repository_restore()
                    {
                        self.scan_workspace();
                    }
                }
                if refresh {
                    self.git_refresh();
                    if self.tools.panel == Panel::Diff {
                        self.load_panel();
                    }
                }
            }
            Job::Config => {
                let changed = !self.config.is_null()
                    && self.config["environment"]["environmentId"]
                        != data["environment"]["environmentId"];
                self.settings
                    .codex_check
                    .config_changed(&self.config, &data);
                self.invalidate_registry_configuration();
                self.invalidate_generator_actions(&data);
                self.invalidate_provider_removal();
                self.invalidate_task_actions();
                if changed || self.forge.awaiting_link() {
                    self.pending_create = None;
                }
                self.config = data;
                self.check_terminal_profile();
                if changed {
                    self.settings
                        .replace_project_profile(self.jobs.last_issued());
                    self.invalidate_checkout();
                    if !self.detail.is_null()
                        && !(self.tools.panel == Panel::Diff && self.begin_repository_restore())
                    {
                        self.scan_workspace();
                        self.git_refresh();
                        if self.tools.panel == Panel::Diff {
                            self.load_review();
                        }
                    }
                } else {
                    self.reconcile_repository();
                }
                self.check_modes();
            }
            Job::Git => self.git = data,
            Job::Open => {
                let project = s(&data, "projectId").to_string();
                let existing = rows(&self.shell, "threads")
                    .iter()
                    .find(|row| row["projectId"] == project);
                if let Some(row) = existing {
                    self.switch(project, s(row, "id").to_owned());
                } else {
                    self.create(project);
                }
            }
            Job::Create => self.complete_create(reply.serial, &data),
            Job::Search => self.receive_inbox_search(reply.serial, data),
            Job::Attachment => {
                self.draft.attachments.push(data);
                self.finish_draft_attachment(reply.serial);
            }
            Job::Guest => self.received_invite(&data),
            Job::ExportAttachment => {}
            Job::Mutate => self.pending_sync = true,
            Job::GrantFolder => self.receive_settings(Job::UpdateProject, data),
            Job::System => self.settings.info = data,
            Job::CheckProviders
            | Job::UsageSettings
            | Job::UseReset
            | Job::CodexFeedback
            | Job::ModeLimits => self.receive_account(job, reply.serial, data),
            Job::Usage => self.receive_usage(reply.serial, data),
            Job::Telemetry
            | Job::ProcessInfo
            | Job::Storage
            | Job::Traces
            | Job::Maintenance
            | Job::Collector
            | Job::Release
            | Job::Triage
            | Job::NativeUpdate => self.receive_metrics(job, data),
            Job::ProviderSettings
            | Job::Settings
            | Job::Bindings
            | Job::CustomKeys
            | Job::Layout
            | Job::UpdateProject
            | Job::NewProject
            | Job::MoveThread
            | Job::Scan => self.receive_settings(job, data),
            _ => self.receive_tools(job, data),
        }
        if matches!(job, Job::Shell | Job::Thread | Job::Config) {
            self.observe_file_scope();
            self.discard_stale_rename();
            self.observe_project_scope(job, reply.serial);
            self.observe_attachment_visit();
            self.reconcile_draft_marks(true);
            self.observe_model_picker();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        use crate::inbox::chrome;
        let key = self.search_key(ui.ctx());
        let controls = self.inbox.sidebar_header(
            ui,
            self.logo.id(),
            &self.shell,
            &self.project,
            chrome::ListMode {
                archived: self.archived,
                grouped: self.settings.prefs.grouped,
            },
            &mut self.query,
        );
        #[cfg(feature = "smoke")]
        if let Some(smoke) = &mut self.smoke {
            smoke.observe_new_button(controls.new_thread.id);
        }
        crate::commands::areas::sidebar(ui, &controls.search);
        if controls.collapse.clicked() {
            self.hidden = true;
        }
        if controls.open.clicked() {
            self.pick_folder();
        }
        self.sidebar_new_thread(&controls.new_thread);
        if std::mem::take(&mut self.commands.search_focus) {
            controls.search.request_focus();
        }
        if controls.archive.clicked() {
            self.settings.park_project();
            // Changing lists leaves the thread generation intact. A pending launch
            // can still complete on the server, but must not take over this visit,
            // even if the user toggles back before its reply arrives.
            self.archive_changed_through = self.jobs.last_issued();
            self.tools.clear_recorded_change();
            self.commands.advance = None;
            self.commands.send_new = None;
            self.archived = !self.archived;
            self.inbox.clear_archive_search(ui.ctx());
            self.query.clear();
            self.results = Value::Null;
            self.refresh();
        } else if !self.archived && controls.search.changed() {
            if self.query.trim().is_empty() {
                self.results = Value::Null;
            } else {
                self.load(
                    Job::Search,
                    "orchestration.searchThreads",
                    json!({"query":self.query.trim(),"limit":50}),
                );
                self.begin_search_notice();
            }
        }
        let query = self
            .inbox
            .sidebar_query(self.archived, &self.query)
            .to_lowercase();
        let searching = !query.is_empty();
        let now = chrono::Utc::now().timestamp_millis();
        let preview = self.folder_preview(now);
        // In the unfiltered list the 32pt header scrolls with its rows.
        let reserve = if preview.is_some() {
            32. + ui.spacing().item_spacing.y
        } else {
            0.
        };
        let height = (ui.available_height() - chrome::FOOTER_HEIGHT + reserve).max(50.);
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.prepare_sidebar_reveal(ui.ctx());
                if self.search_results(ui, &controls.search, &query, key) {
                    return;
                }
                let threads = rows(&self.shell, "threads").to_vec();
                let projects = rows(&self.shell, "projects").to_vec();
                let env = s(&self.config["environment"], "environmentId");
                let (mut visible, pin_count) =
                    self.inbox
                        .sidebar_rows(&threads, self.archived, &query, now, &self.shell, env);
                let mut shelf = self
                    .inbox
                    .take_settled(&mut visible, &self.shell, env, preview);
                if visible.is_empty() && shelf.as_ref().is_none_or(|s| s.is_empty()) {
                    caption(
                        ui,
                        crate::locale::tr("No threads found", "표시할 대화가 없습니다."),
                    );
                }
                // A single expanded project is already identified on every
                // card. Never drop a collapsed, empty or compact group.
                let single = projects.len() == 1
                    && !visible.is_empty()
                    && !self.settings.prefs.compact
                    && !self.inbox.collapsed.contains(s(&projects[0], "id"))
                    && visible.iter().all(|t| t["projectId"] == projects[0]["id"]);
                if !self.settings.prefs.grouped {
                    for t in visible {
                        self.inbox_row(ui, t);
                    }
                    self.show_settled(ui, shelf);
                    return;
                }
                let (pins, local) = visible.split_at(pin_count);
                for t in pins {
                    self.inbox_row(ui, t);
                }
                let folders = self.project_folders(&projects, local, preview, searching);
                for (project, folder) in projects.iter().zip(folders) {
                    let pid = s(project, "id");
                    if single {
                        self.show_folder(ui, folder);
                        break;
                    }
                    // Include pins when deciding whether a filtered folder
                    // has a destination or a parked-only reveal.
                    let first = pins
                        .iter()
                        .copied()
                        .find(|t| t["projectId"] == pid)
                        .or(folder.first);
                    if first.is_none() && (searching || self.archived || self.inbox.filtered()) {
                        continue;
                    }
                    // A project with only parked conversations isn't empty.
                    // Its title reveals the shelf, never opens an unseen row.
                    let parked = shelf
                        .as_ref()
                        .filter(|_| first.is_none())
                        .and_then(|list| list.first_for(pid));
                    ui.horizontal(|ui| {
                        let name = chrome::paint::project_name(project);
                        let collapse = folder.collapsed;
                        // The normal heading is one disclosure button, even
                        // over the name or dot. Only + can create a thread.
                        let disclosure = preview.is_some() && parked.is_none();
                        let target = first.map(|t| s(t, "id")).or(parked);
                        let scope = if disclosure {
                            // Keep focus when folding, not across visits, a
                            // replaced checkout, or a retargeted gesture.
                            egui::UiBuilder::new().id_salt((
                                "sidebar-project-fold",
                                self.generation,
                                self.archive_changed_through,
                                &self.project,
                                &self.thread,
                                s(&self.config["environment"], "environmentId"),
                                pid,
                                s(project, "workspaceRoot"),
                                s(project, "createdAt"),
                                target,
                            ))
                        } else {
                            egui::UiBuilder::new().id_salt((
                                if parked.is_some() {
                                    "sidebar-project-reveal"
                                } else {
                                    "sidebar-project-title"
                                },
                                pid,
                                collapse,
                                target,
                            ))
                        };
                        let hint = if disclosure {
                            crate::locale::tr(
                                "Expand or collapse this project",
                                "프로젝트 접기 및 펼치기",
                            )
                        } else {
                            crate::locale::tr(
                                "Use the folder icon to expand or collapse this project",
                                "폴더 아이콘으로 목록 접기 및 펼치기",
                            )
                        };
                        let r = ui
                            .scope_builder(scope, |ui| {
                                folder.heading(ui, name, pid == self.project)
                            })
                            .inner
                            .on_hover_text(format!("{}\n{hint}", folder.description(name)));
                        let toggle = if disclosure {
                            self.folder_toggle(&r)
                        } else {
                            r.secondary_clicked()
                                || r.clicked()
                                    && (collapse
                                        || r.interact_pointer_pos()
                                            .is_some_and(|pos| pos.x < r.rect.left() + 24.))
                        };
                        if toggle {
                            if collapse {
                                self.inbox.collapsed.remove(pid);
                            } else {
                                self.inbox.collapsed.insert(pid.to_string());
                            }
                        } else if !disclosure && r.clicked() {
                            if let Some(first) = first {
                                self.switch(pid.into(), s(first, "id").into());
                            } else if let Some(list) = &mut shelf {
                                list.reveal(pid);
                            }
                        }
                        let add = ui
                            .push_id(("sidebar-project-create", pid), |ui| {
                                button(ui, Icon::Plus, "", false)
                            })
                            .inner;
                        let label = chrome::paint::project_add_label(project);
                        add.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                add.enabled(),
                                &label,
                            )
                        });
                        if add.on_hover_text(label).clicked() {
                            self.create(pid.into());
                        }
                    });
                    self.show_folder(ui, folder);
                    ui.add_space(12.);
                }
                self.show_settled(ui, shelf);
            });
        if preview.is_none() {
            self.inbox
                .settled_bar(ui, &self.shell, !self.archived && !searching);
        }
        let utilities = chrome::footer(ui, |ui| self.forge_nav(ui));
        if utilities.settings.clicked() {
            self.open_settings(0);
        }
        if utilities.usage.clicked() {
            self.open_settings(6);
        }
        if utilities.project.clicked() {
            self.open_settings(1);
        }
        if utilities.palette.clicked() {
            self.show_palette();
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        if self.forge.open() {
            self.forge_header(ui);
            return;
        }
        ui.horizontal_centered(|ui| {
            let bar = crate::inbox::chrome::Workspace {
                #[cfg(feature = "athena-preview")]
                outputs: self.sample_button_scope(),
                project: self.project_row(),
                thread: &self.detail["thread"],
                config: &self.config,
                generation: self.generation,
                hidden: self.hidden,
                panel: self.tools.panel,
                previous: self.commands.previous_panel,
                inline: self.details_toggle(ui),
            }
            .draw(ui);
            if bar.reveal {
                self.hidden = false;
            }
            egui::Popup::menu(&bar.title).show(|ui| {
                if let Some(t) = rows(&self.shell, "threads")
                    .iter()
                    .find(|row| row["id"] == self.thread)
                    .cloned()
                {
                    self.inbox_menu(ui, &t, false);
                    ui.separator();
                }
                self.guest_menu(ui);
                self.handoff_menu(ui);
                self.related_menu(ui);
                self.rename_menu(ui);
                if ui
                    .add_enabled(
                        !rows(&self.detail, "messages").is_empty()
                            && self.detail["thread"]["titleRegeneration"].is_null(),
                        egui::Button::new(crate::locale::tr(
                            "Regenerate title with model",
                            "모델로 제목 다시 생성",
                        )),
                    )
                    .clicked()
                {
                    self.command(
                        Job::Mutate,
                        json!({"type":"thread.metadata.update","regenerateTitle":true}),
                    );
                    ui.close();
                }
                if self.detail["thread"]["lastTitleRegeneration"]["status"] == "failed" {
                    ui.colored_label(
                        error_color(),
                        crate::locale::tr(
                            "Could not generate a title. Check your provider settings.",
                            "제목 생성에 실패했습니다. 제공자 설정을 확인하세요.",
                        ),
                    );
                }
                if let Some(action) = self.title_thread_action(ui, &bar.title) {
                    self.command(Job::Mutate, json!({"type":action}));
                    ui.close();
                }
            });
            #[cfg(feature = "athena-preview")]
            if bar.expand_outputs && self.tools.inline_outputs(ui.ctx(), self.commands.maximized) {
                self.commands.maximized = true;
            }
            if let Some(panel) = bar.panel {
                #[cfg(feature = "athena-preview")]
                if self.tools.panel == Panel::AthenaPreview {
                    self.commands.maximized = false;
                }
                if panel == self.tools.panel && !matches!(panel, Panel::Terminal | Panel::Side) {
                    self.commands.previous_panel = panel;
                }
                self.toggle_panel(panel);
            }
        });
    }

    pub fn pick_folder(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(crate::locale::tr(
                "Open project folder",
                "프로젝트 폴더 열기",
            ))
            .pick_folder()
        {
            self.open(path);
        }
    }
}

impl eframe::App for App {
    #[cfg(feature = "smoke")]
    fn raw_input_hook(&mut self, _ctx: &Context, input: &mut egui::RawInput) {
        if let Some(smoke) = &mut self.smoke {
            smoke.raw_input(input);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.remember();
        #[cfg(target_os = "macos")]
        self.shutdown.on_exit(&self.jobs.runtime);
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Some(reply) = self.jobs.receive() {
            self.receive(reply);
        }
        self.inbox_tick(ctx);
        if self.jobs.workspace.restart_ready() && !self.tools.dirty() && !self.jobs.busy(Job::Send)
        {
            self.remember();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(key) = self.jobs.requested_thread() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.load(
                Job::Focus,
                "orchestration.getThreadProjection",
                json!({"threadId":key}),
            );
        }
        self.pending_sync |= self.jobs.changed();
        if self.jobs.config_changed() {
            self.load(Job::Config, "server.getConfig", json!({}));
        }
        if self.pending_sync && !self.jobs.busy(Job::Thread) && !self.jobs.busy(Job::Shell) {
            self.refresh();
        }
        if self.last_git.elapsed() > Duration::from_secs(8) && !self.jobs.busy(Job::Git) {
            self.git_refresh();
        }
        ctx.request_repaint_after(Duration::from_secs(8));
        if self.last_save.elapsed() >= Duration::from_millis(800) {
            self.remember();
        }
        ctx.request_repaint_after(Duration::from_millis(850));
        self.settings.apply(ctx);
        self.pages.tick(ctx, &self.jobs, &self.thread);
        self.browser_tick();
        self.device_tick(ctx);
        self.voice_tick(ctx);
        #[cfg(feature = "athena-preview")]
        let _outputs_input = self.prepare_outputs_sheet(ctx);
        self.shortcuts(ctx);
        if !self.hidden
            && (self.tools.panel == Panel::None
                || self.outputs_sheet_layout(ctx)
                || self.forge.open()
                || ctx.content_rect().width() > 800.)
        {
            egui::SidePanel::left("threads")
                .default_width(256.)
                .width_range(crate::inbox::chrome::width_range(
                    ctx.content_rect().width(),
                ))
                .resizable(true)
                .frame(
                    Frame::new()
                        .fill(side())
                        .inner_margin(crate::inbox::chrome::MARGIN),
                )
                .show(ctx, |ui| self.sidebar(ui));
        }
        egui::TopBottomPanel::top("header")
            .exact_height(52.)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(canvas())
                    .inner_margin(crate::inbox::chrome::WORKSPACE_MARGIN),
            )
            .show(ctx, |ui| self.header(ui));
        if let Some(message) = self.error.clone() {
            egui::TopBottomPanel::top("error").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if button(ui, Icon::Close, "", false).clicked() {
                        self.error = None;
                    }
                    ui.colored_label(error_color(), message);
                });
            });
        }
        if self.forge.open() {
            self.forge_view(ctx);
        } else {
            if self.tools.panel != Panel::None {
                self.side_panel(ctx);
            }
            if self.tools.panel == Panel::None || !self.commands.maximized {
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(canvas()))
                    .show(ctx, |ui| self.chat_canvas(ui));
            }
        }
        self.end_file_frame();
        self.git_windows(ctx);
        self.settings_window(ctx);
        self.handoff_dialog(ctx);
        self.guest_dialog(ctx);
        self.tag_window(ctx);
        self.command_windows(ctx);
        self.history_windows(ctx);
        self.rename_window(ctx);
        crate::commands::areas::finish(self, ctx);
        #[cfg(any(test, feature = "athena-preview"))]
        self.apply_sample_quote(ctx);
        #[cfg(feature = "smoke")]
        if let Some(mut smoke) = self.smoke.take() {
            smoke.tick(self, ctx);
            self.smoke = Some(smoke);
        }
    }
}
