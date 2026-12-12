//! In-process host port. T3 owns the live caller, the thread and the decision UI.
//! Programs, data paths and continuation tokens are never tool input fields.
use crate::chat;
use athena_core::EngineError;
pub use athena_storage::publication::Receipt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
type Result<T> = std::result::Result<T, EngineError>;

pub const CONTRACT_VERSION: u16 = 1;

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub enum AttachmentType {
    #[default]
    #[serde(rename = "text/csv")]
    Csv,
    #[serde(rename = "model/step")]
    Step,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Begin,
    Literature,
    Review,
    SavePdf,
    Catalog,
    Plugin,
    Engineering,
    Rc,
    Signal,
    AnalyzeCsv,
    Compare,
    Report,
    Status,
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub action: Action,
    pub input: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Trial {
    pub receipt: Receipt,
    pub baseline: f64,
    pub proposed: f64,
    pub minimum: f64,
    pub improvement: f64,
    pub reproduced: bool,
    pub supported: bool,
    pub seed: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub receipt: Receipt,
    pub summary: String,
    pub summary_ko: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Study {
    pub status: String,
    pub goal: Option<String>,
    pub remaining_steps: usize,
    pub sources: usize,
    pub with_excerpts: usize,
    pub reviewed: bool,
    pub findings: Vec<Finding>,
    pub pending: Option<String>,
    pub last_step: Option<String>,
    pub revision: Option<String>,
    pub last_error: Option<String>,
    pub remaining_seconds: u64,
    pub searches: u32,
    pub experiments: u32,
    pub first_output: usize,
    pub trials: Vec<Trial>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutputIndex {
    pub contract_version: u16,
    pub outputs: Vec<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub study: Option<Study>,
}

impl Default for OutputIndex {
    fn default() -> Self {
        Self {
            contract_version: CONTRACT_VERSION,
            outputs: Vec::new(),
            study: None,
        }
    }
}

pub struct Artifact {
    pub receipt: Receipt,
    pub bytes: Vec<u8>,
    pub trial: Option<Trial>,
}

/// A session must be created by the host **after** authorizing the selected thread.
/// Use the existing Athena data root, independent of the T3 host's own database.
#[derive(Clone, Debug)]
pub struct ResearchSession {
    root: PathBuf,
    thread: String,
}

pub enum Response {
    Result(Value),
    Approval(PendingApproval),
}

/// Passed to a trusted view, never to a provider. Dropping the value declines.
/// The host must recheck the requesting turn is still active before accepting.
pub struct PendingApproval {
    pub message: String,
    session: ResearchSession,
    body: String,
    digest: String,
}

impl PendingApproval {
    pub fn thread(&self) -> &str {
        &self.session.thread
    }
    pub async fn accept(self) -> Result<Value> {
        let response = chat::invoke(self.session.root, self.body, self.digest).await?;
        if response.get("approval").is_some() {
            return Err(EngineError::new(
                "approval_changed",
                "The request changed. Ask again.",
            ));
        }
        Ok(response)
    }
}

impl ResearchSession {
    pub fn new(root: impl AsRef<Path>, thread: impl Into<String>) -> Result<Self> {
        let thread = thread.into();
        if thread.trim().is_empty() || thread.len() > 512 || root.as_ref().as_os_str().is_empty() {
            return Err(EngineError::new(
                "invalid_thread",
                "Select a valid workspace thread.",
            ));
        }
        Ok(Self {
            root: root.as_ref().to_owned(),
            thread,
        })
    }

    /// The web host's --base-dir stores its research data in userdata.
    pub fn from_t3_home(home: impl AsRef<Path>, thread: impl Into<String>) -> Result<Self> {
        Self::new(home.as_ref().join("userdata"), thread)
    }

    pub fn thread(&self) -> &str {
        &self.thread
    }

    pub async fn request(&self, call: ToolCall) -> Result<Response> {
        let body =
            json!({"thread":self.thread,"action":call.action,"input":call.input}).to_string();
        let result = chat::invoke(self.root.clone(), body.clone(), String::new()).await?;
        if let Some(prompt) = result.get("approval") {
            let (Some(message), Some(digest)) =
                (prompt["message"].as_str(), prompt["digest"].as_str())
            else {
                return Err(EngineError::new(
                    "invalid_prompt",
                    "No valid approval prompt.",
                ));
            };
            return Ok(Response::Approval(PendingApproval {
                message: message.to_owned(),
                session: self.clone(),
                body,
                digest: digest.to_owned(),
            }));
        }
        Ok(Response::Result(result))
    }

    pub fn interrupt(&self) {
        chat::interrupt(&self.root, &self.thread)
    }

    pub async fn outputs(&self) -> Result<OutputIndex> {
        self.off_thread(|s| chat::index(&s.root, &s.thread)).await
    }

    pub async fn open(&self, receipt: &Receipt) -> Result<Artifact> {
        let expected = receipt.clone();
        self.off_thread(move |s| {
            let artifact = chat::artifact(&s.root, &s.thread, &expected.name, expected.version)?;
            if artifact.receipt != expected {
                return Err(EngineError::new(
                    "changed_edition",
                    "The output edition has changed.",
                ));
            }
            Ok(artifact)
        })
        .await
    }

    pub async fn attach_csv(&self, bytes: Vec<u8>, expected_sha256: String) -> Result<Receipt> {
        self.attach(AttachmentType::Csv, bytes, expected_sha256)
            .await
    }
    pub async fn attach(
        &self,
        kind: AttachmentType,
        bytes: Vec<u8>,
        expected_sha256: String,
    ) -> Result<Receipt> {
        self.off_thread(move |s| chat::attach(&s.root, &s.thread, bytes, &expected_sha256, kind))
            .await
    }

    async fn off_thread<T: Send + 'static>(
        &self,
        f: impl FnOnce(Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let session = self.clone();
        tokio::task::spawn_blocking(move || f(session))
            .await
            .map_err(|_| EngineError::new("worker_stopped", "Research worker stopped."))?
    }
}
