//! UI work is asynchronous. Replies to superseded reads never replace the
//! current thread, file or search results. All terminal writes share a FIFO.
use serde_json::Value;
use std::{collections::HashMap, path::PathBuf, sync::mpsc};
use t3_server::Workspace;
use tokio::runtime::Handle;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Job {
    Device(crate::panels::device::Operation),
    BrowserList,
    BrowserOpen,
    BrowserClose,
    BrowserProfiles,
    BrowserServers,
    BrowserStore,
    Guest,
    ExportAttachment,
    Connections,
    Access,
    Peer,
    RelayInfo,
    RelayClient,
    RelayAction,
    RelayLogin,
    MoveOptions,
    Handoff,
    Registry(crate::settings::registry::Operation),
    GeneratorList,
    GeneratorSave,
    ProviderSignIn,
    ProviderInstall,
    Agent(crate::settings::agents::Operation),
    Sessions,
    ImportHistory,
    Forge(crate::forge::Task),
    Focus,
    Flows,
    FlowDetail,
    FlowAction,
    Definitions,
    DefinitionAction,
    FlowHooks,
    FlowStore,
    Scheduled,
    TaskAction,
    Deliveries,
    Delivery,
    HookListener,
    CheckProviders,
    CheckCodex((i64, u64)),
    UsageSettings,
    UseReset,
    CodexFeedback,
    ModeLimits,
    ApplyPermission,
    Usage,
    Telemetry,
    ProcessInfo,
    Storage,
    Traces,
    Maintenance,
    Collector,
    Triage,
    Release,
    NativeUpdate,
    GrantFolder,
    System,
    Settings,
    ModelFavorite,
    ProviderSettings,
    Bindings,
    CustomKeys,
    Layout,
    UpdateProject,
    NewProject,
    MoveThread,
    Scan,
    Refs,
    Branches,
    Commit,
    CommitList,
    DiffBlob,
    WorkspaceFolders,
    TaskFolder,
    ChangeRepo,
    Setup,
    Rewind,
    Fork,
    Side,
    SideSend,
    Shell,
    Visit,
    Thread,
    Config,
    Git,
    Files,
    FilePicker,
    ComposerPath,
    Read,
    Save,
    Diff,
    Create,
    Open,
    Search,
    Send,
    Mutate,
    PtyOpen,
    PtyRead,
    PtyResize,
    PtyWrite,
    PtyClose,
    Attachment,
}

pub struct Reply {
    pub job: Job,
    pub generation: u64,
    pub result: Result<Value, String>,
    pub(crate) serial: u64,
}

#[derive(Clone)]
struct Sender {
    output: mpsc::Sender<Reply>,
    ctx: egui::Context,
}

impl Sender {
    fn send(&self, reply: Reply) {
        if self.output.send(reply).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

pub struct Jobs {
    pub workspace: Workspace,
    pub(crate) runtime: Handle,
    pub browser: tokio::sync::broadcast::Receiver<Value>,
    sender: Sender,
    rx: mpsc::Receiver<Reply>,
    active: HashMap<Job, u64>,
    revisions: tokio::sync::watch::Receiver<i64>,
    configuration: tokio::sync::watch::Receiver<i64>,
    config_revision: Option<i64>,
    access: tokio::sync::watch::Receiver<u64>,
    focus: tokio::sync::watch::Receiver<Option<String>>,
    terminal_output: tokio::sync::watch::Receiver<()>,
    next: u64,
    tty: tokio::sync::mpsc::Sender<(u64, u64, Value)>,
}

impl Jobs {
    pub fn new(ctx: &egui::Context, workspace: Workspace, runtime: Handle) -> Self {
        let (output, rx) = mpsc::channel();
        let sender = Sender {
            output,
            ctx: ctx.clone(),
        };
        let revisions = workspace.revisions();
        let mut suggested = workspace.suggestion_changes();
        let repaint = ctx.clone();
        runtime.spawn(async move {
            while suggested.changed().await.is_ok() {
                repaint.request_repaint();
            }
        });
        let configuration = workspace.config_changes();
        let mut changed = configuration.clone();
        let repaint = ctx.clone();
        runtime.spawn(async move {
            while changed.changed().await.is_ok() {
                repaint.request_repaint();
            }
        });
        let access = workspace.access_changes();
        let mut permissions = access.clone();
        let repaint = ctx.clone();
        runtime.spawn(async move {
            while permissions.changed().await.is_ok() {
                repaint.request_repaint();
            }
        });
        let focus = workspace.focus_requests();
        let mut requests = focus.clone();
        let repaint = ctx.clone();
        runtime.spawn(async move {
            while requests.changed().await.is_ok() {
                repaint.request_repaint();
            }
        });
        let mut wake = revisions.clone();
        let terminal_output = workspace.terminal_changes();
        let mut tty_wake = terminal_output.clone();
        let repaint = ctx.clone();
        runtime.spawn(async move {
            while tty_wake.changed().await.is_ok() {
                repaint.request_repaint_after(std::time::Duration::from_millis(16));
            }
        });
        let ctx = ctx.clone();
        runtime.spawn(async move {
            while wake.changed().await.is_ok() {
                ctx.request_repaint();
            }
        });
        let (tty, mut writes) = tokio::sync::mpsc::channel::<(u64, u64, Value)>(64);
        let target = workspace.clone();
        let feedback = sender.clone();
        runtime.spawn(async move {
            while let Some((serial, generation, input)) = writes.recv().await {
                let result = target
                    .call("terminal.write", input)
                    .await
                    .map_err(|e| e.to_string());
                feedback.send(Reply {
                    job: Job::PtyWrite,
                    serial,
                    generation,
                    result,
                });
            }
        });
        let browser = workspace.browser_changes();
        let mut changed = browser.resubscribe();
        let repaint = sender.ctx.clone();
        runtime.spawn(async move {
            while !matches!(
                changed.recv().await,
                Err(tokio::sync::broadcast::error::RecvError::Closed)
            ) {
                repaint.request_repaint();
            }
        });
        Self {
            workspace,
            runtime,
            browser,
            sender,
            rx,
            access,
            focus,
            active: HashMap::new(),
            revisions,
            configuration,
            config_revision: None,
            terminal_output,
            next: 0,
            tty,
        }
    }

    pub fn follow_peer(&self, input: Value) -> tokio::sync::mpsc::Receiver<Result<Value, String>> {
        let _runtime = self.runtime.enter();
        self.workspace.follow_peer(input)
    }
    pub fn requested_thread(&mut self) -> Option<String> {
        if self.focus.has_changed().unwrap_or(false) {
            self.focus.borrow_and_update().clone()
        } else {
            None
        }
    }

    pub fn access_changed(&mut self) -> bool {
        let result = self.access.has_changed().unwrap_or(false);
        self.access.borrow_and_update();
        result
    }

    pub fn terminal_changed(&mut self) -> bool {
        let result = self.terminal_output.has_changed().unwrap_or(false);
        self.terminal_output.borrow_and_update();
        result
    }

    pub(crate) fn provider_clock(&self) -> (i64, u64) {
        (*self.configuration.borrow(), *self.access.borrow())
    }

    pub(crate) fn provider_catalog_ready(&self, clock: (i64, u64)) -> bool {
        self.config_revision == Some(clock.0)
            && self.provider_clock() == clock
            && matches!(self.configuration.has_changed(), Ok(false))
            && self.access.has_changed().is_ok()
            && !self.active.keys().any(|job| {
                matches!(
                    job,
                    Job::CheckCodex(_)
                        | Job::Config
                        | Job::CheckProviders
                        | Job::Settings
                        | Job::ProviderSettings
                        | Job::ProviderInstall
                        | Job::ProviderSignIn
                        | Job::UsageSettings
                        | Job::UseReset
                )
            })
    }

    pub fn config_changed(&mut self) -> bool {
        let updated = self.configuration.has_changed().unwrap_or(false);
        self.configuration.borrow_and_update();
        updated
    }

    // Do not consume the subscription change that drives refresh().
    pub(crate) fn current_revision(&self) -> Option<u64> {
        u64::try_from(*self.revisions.borrow()).ok()
    }

    pub fn changed(&mut self) -> bool {
        if self.revisions.has_changed().unwrap_or(false) {
            self.revisions.borrow_and_update();
            true
        } else {
            false
        }
    }

    pub(crate) fn last_issued(&self) -> u64 {
        self.next
    }

    pub fn busy(&self, job: Job) -> bool {
        self.active.contains_key(&job)
    }

    // Discard only UI reads. No user-initiated write or its confirmation
    // is cancelled here. receive() already ignores superseded serials.
    pub(crate) fn forget_checkout_reads(&mut self) {
        for job in [
            Job::Git,
            Job::Diff,
            Job::DiffBlob,
            Job::CommitList,
            Job::Refs,
        ] {
            self.active.remove(&job);
        }
    }
    pub(crate) fn forget_folder_reads(&mut self) {
        self.active.remove(&Job::WorkspaceFolders);
        self.active.remove(&Job::TaskFolder);
    }

    pub fn submit(&mut self, job: Job, generation: u64, method: &'static str, input: Value) {
        self.next += 1;
        let serial = self.next;
        self.active.insert(job, serial);
        // Do not act on a card from a stale or failed config read.
        if job == Job::Config {
            self.config_revision = Some(*self.configuration.borrow());
        }
        let sender = self.sender.clone();
        if job == Job::PtyWrite {
            if self.tty.try_send((serial, generation, input)).is_err() {
                sender.send(Reply {
                    job,
                    serial,
                    generation,
                    result: Err("터미널 입력 대기열이 가득 찼습니다.".into()),
                });
            }
            return;
        }
        let target = self.workspace.clone();
        self.runtime.spawn(async move {
            let result = match job {
                Job::CheckCodex((version, access))
                    if *target.config_changes().borrow() != version
                        || *target.access_changes().borrow() != access =>
                {
                    Ok(Value::Null)
                }
                Job::ImportHistory => target.import_folder_history(input).await,
                Job::GrantFolder => target.track_folder(input).await,
                Job::Attachment => {
                    target
                        .attach_file(PathBuf::from(input.as_str().unwrap_or_default()))
                        .await
                }
                Job::Open => {
                    target
                        .open_folder(PathBuf::from(input.as_str().unwrap_or_default()))
                        .await
                }
                _ => target.call(method, input).await,
            };
            sender.send(Reply {
                job,
                generation,
                serial,
                result: result.map_err(|e| e.to_string()),
            });
        });
    }

    pub fn receive(&mut self) -> Option<Reply> {
        while let Ok(reply) = self.rx.try_recv() {
            if self.active.get(&reply.job) == Some(&reply.serial) {
                self.active.remove(&reply.job);
                if reply.job == Job::Config && reply.result.is_err() {
                    self.config_revision = None;
                }
                return Some(reply);
            }
            if reply.result.is_err() && matches!(reply.job, Job::Mutate | Job::PtyWrite) {
                return Some(reply);
            }
        }
        None
    }
}
