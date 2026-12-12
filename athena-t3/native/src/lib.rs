//! Desktop adapter for the native T3 window and its in-process worker.
//! Keep T3's own profile separate. An authenticated workspace supplies thread
//! identity. Provider tool arguments contain only an action and its input.
use anyhow::{Result, ensure};
pub use athena_panel::book::{Book, Reading};
pub use athena_panel::host::{
    Action, Artifact, AttachmentType, CONTRACT_VERSION, Finding, OutputIndex, Receipt, Study,
    ToolCall, Trial,
};
use athena_panel::host::{PendingApproval, ResearchSession, Response};
use serde_json::Value;
use std::path::Path;
use std::{future::Future, pin::Pin, sync::Arc};

/// Snapshot supplied by the host, never parsed from model arguments.
#[derive(Debug, Default, Clone)]
pub struct ThreadState {
    pub id: String,
    pub archived: bool,
    pub deleted: bool,
    pub normal_mode: bool,
    pub active_runs: Vec<String>,
}

pub type Projection<'a> = Pin<Box<dyn Future<Output = Result<ThreadState>> + Send + 'a>>;
pub trait ThreadLookup: Send + Sync + 'static {
    fn lookup<'a>(&'a self, thread: &'a str) -> Projection<'a>;
}

mod panel;
pub mod provider;
pub use panel::{TurnActivity, approval_panel, results_for_turn, results_panel};

#[derive(Clone)]
pub struct ThreadResearch {
    workspace: Arc<dyn ThreadLookup>,
    session: ResearchSession,
}

pub enum ToolResponse {
    Complete(Value),
    AwaitingUser(Approval),
}

/// A handle is owned by the view. It cannot be serialized into provider context.
pub struct Approval {
    research: ThreadResearch,
    run_id: String,
    pending: PendingApproval,
}

impl Approval {
    pub fn message(&self) -> &str {
        &self.pending.message
    }
    pub fn thread(&self) -> &str {
        self.pending.thread()
    }
    pub async fn approve(self) -> Result<Value> {
        self.research.check(Some(&self.run_id)).await?;
        Ok(self.pending.accept().await?)
    }
    pub fn decline(self) {}
}

impl ThreadResearch {
    /// `home` is Athena's --base-dir. It is never the live T3 installation.
    pub async fn bind(workspace: impl ThreadLookup, home: &Path, thread: &str) -> Result<Self> {
        let session = ResearchSession::from_t3_home(home, thread)?;
        let bound = Self {
            workspace: Arc::new(workspace),
            session,
        };
        bound.check(None).await?;
        Ok(bound)
    }
    async fn check(&self, run: Option<&str>) -> Result<()> {
        let thread = self.session.thread();
        let current = self.workspace.lookup(thread).await?;
        ensure!(
            current.id == thread && !current.deleted,
            "Select an existing thread."
        );
        if let Some(run) = run {
            ensure!(
                !run.is_empty() && !current.archived && current.normal_mode,
                "Use a live chat turn in normal mode."
            );
            ensure!(
                current.active_runs.iter().any(|id| id == run),
                "The requesting turn has ended."
            );
        }
        Ok(())
    }
    pub async fn outputs(&self) -> Result<OutputIndex> {
        self.check(None).await?;
        Ok(self.session.outputs().await?)
    }
    pub async fn open(&self, r: &Receipt) -> Result<Artifact> {
        self.check(None).await?;
        Ok(self.session.open(r).await?)
    }
    async fn writable(&self) -> Result<()> {
        let thread = self.session.thread();
        let current = self.workspace.lookup(thread).await?;
        ensure!(
            current.id == thread && !current.deleted && !current.archived,
            "Select a writable thread."
        );
        Ok(())
    }
    pub async fn attach_csv(&self, bytes: Vec<u8>, sha256: String) -> Result<Receipt> {
        self.writable().await?;
        Ok(self.session.attach_csv(bytes, sha256).await?)
    }
    pub async fn attach_step(&self, bytes: Vec<u8>, sha256: String) -> Result<Receipt> {
        self.writable().await?;
        Ok(self
            .session
            .attach(AttachmentType::Step, bytes, sha256)
            .await?)
    }
    /// Called by the in-process provider adapter with the authenticated run ID.
    pub async fn dispatch(&self, run_id: &str, call: ToolCall) -> Result<ToolResponse> {
        self.check(Some(run_id)).await?;
        Ok(match self.session.request(call).await? {
            Response::Result(result) => ToolResponse::Complete(result),
            Response::Approval(pending) => ToolResponse::AwaitingUser(Approval {
                research: self.clone(),
                run_id: run_id.into(),
                pending,
            }),
        })
    }
    pub fn interrupt(&self) {
        self.session.interrupt()
    }
}

#[cfg(feature = "viewers")]
pub mod views;
