//! Desktop presentation of the same scoped approval used by headless tool callers.
use super::{host, research_api::workflow};
use athena_runtime::chat_tools::approval::{
    ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision,
};
use tauri::AppHandle;

pub(super) struct DesktopApproval(pub AppHandle);
impl ApprovalBroker for DesktopApproval {
    fn requires_foreground_selection(&self) -> bool {
        true
    }

    fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async move {
            let owner = host(&self.0)?;
            workflow::require_selection(&owner.store, &request.project, &request.session)?;
            let approved = workflow::confirm(&self.0, request.message.clone()).await;
            match approved {
                Ok(()) => {
                    workflow::require_selection(&owner.store, &request.project, &request.session)?;
                    Ok(Decision::Approve)
                }
                Err(error) if error.code == "approval_declined" => Ok(Decision::Deny),
                Err(error) => Err(error),
            }
        })
    }
}
