//! Host-registered tools for one conversation run. Team members never inherit them.
pub mod approval;
pub mod browser;
pub mod csv;
pub mod dispatch;
pub mod freecad;
pub mod mcp;
pub mod ngspice;

use crate::{check_active, CancellationToken};
use athena_core::{EngineError, ToolDefinition};
use athena_storage::DesktopStore;
use serde_json::Value;
use std::{future::Future, pin::Pin};
use tokio::time::Instant;

pub trait Tool: Send + Sync {
    fn definition(&self) -> ToolDefinition;
    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a>;

    /// Side-effecting tools are single-use by default. Repeatable tools still run at most once per turn.
    fn max_calls_per_run(&self) -> usize {
        1
    }
}

pub fn max_tool_rounds(tools: &[Box<dyn Tool>]) -> usize {
    tools
        .iter()
        .map(|tool| tool.max_calls_per_run().clamp(1, 4))
        .sum()
}

pub type Call<'a> = Pin<Box<dyn Future<Output = Result<Output, EngineError>> + Send + 'a>>;

pub struct Scope<'a> {
    pub store: &'a DesktopStore,
    pub project: &'a str,
    pub session: &'a str,
    pub run: &'a str,
    pub cancel: &'a CancellationToken,
    pub deadline: Instant,
}

impl Scope<'_> {
    pub fn check_active(&self) -> Result<(), EngineError> {
        check_active(self.cancel, self.deadline)
    }
}

pub struct Output {
    pub result: Value,
    pub artifacts: Vec<Artifact>,
}

pub struct Artifact {
    pub name: String,
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy)]
pub struct Access<'a> {
    pub store: &'a DesktopStore,
    pub project: &'a str,
    pub tools: &'a [Box<dyn Tool>],
}

/// Host-observed inputs and capabilities for the current conversation.
pub struct Capabilities {
    pub attachment: Option<athena_storage::publication::Receipt>,
    pub approval: std::sync::Arc<dyn approval::ApprovalBroker>,
    pub browser: Option<std::sync::Arc<dyn browser::BrowserPort>>,
    pub freecad: bool,
}

/// Assemble the same project catalogue for model-assisted chat or direct execution.
/// The caller supplies only host-observed inputs and an independent approval broker.
pub fn registered(
    store: &DesktopStore,
    project: &str,
    session: &str,
    capabilities: Capabilities,
) -> Result<Vec<Box<dyn Tool>>, EngineError> {
    store.require_writable_session(project, session)?;
    let Capabilities {
        attachment,
        approval,
        browser,
        freecad,
    } = capabilities;
    let mut tools: Vec<Box<dyn Tool>> = Vec::new();
    if let Some(source) = attachment {
        let verified = store.chat_attachment_receipt(
            project,
            session,
            &source.name,
            source.version,
            &source.sha256,
        )?;
        if source != verified
            || source.media_type != "text/csv"
            || !(1..=athena_tooling::csv::MAX_INPUT).contains(&source.size)
        {
            return Err(EngineError::new(
                "invalid_csv",
                "Attach a UTF-8 CSV of at most 1 MiB in this conversation.",
            ));
        }
        tools.push(Box::new(csv::Csv {
            source,
            approve: approval.clone(),
        }));
    }
    if let Some(port) = browser {
        tools.extend(browser::tools(port, approval.clone()));
    }
    if freecad && athena_tooling::freecad::require_installation().is_ok() {
        tools.extend(freecad::tools(approval.clone()));
    }
    tools.extend(mcp::registered_tools(store, project, approval)?);
    Ok(tools)
}
