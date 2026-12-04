//! A trusted host decides a specific tool call. Models never supply this decision.
use super::Scope;
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{future::Future, pin::Pin};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRequest {
    pub tool: String,
    pub project: String,
    pub session: String,
    pub run: String,
    pub arguments: Value,
    pub subject: Value,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Deny,
}

pub type ApprovalFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Decision, EngineError>> + Send + 'a>>;

pub trait ApprovalBroker: Send + Sync {
    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a>;
}

impl Scope<'_> {
    pub async fn approve(
        &self,
        broker: &dyn ApprovalBroker,
        tool: &str,
        arguments: &Value,
        subject: Value,
        message: String,
    ) -> Result<(), EngineError> {
        self.check_active()?;
        let request = ApprovalRequest {
            tool: tool.into(),
            project: self.project.into(),
            session: self.session.into(),
            run: self.run.into(),
            arguments: arguments.clone(),
            subject,
            message,
        };
        let decision = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return self.check_active(),
            _ = tokio::time::sleep_until(self.deadline) => return self.check_active(),
            decision = broker.decide(&request) => decision?,
        };
        self.check_active()?;
        match decision {
            Decision::Approve => Ok(()),
            Decision::Deny => Err(EngineError::new(
                "approval_declined",
                "The operator declined this tool call.",
            )),
        }
    }
}
