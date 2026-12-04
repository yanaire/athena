use super::{
    browser::{self, tabs},
    host,
    research_api::workflow,
};
use athena_core::EngineError;
use athena_runtime::chat_tools::browser::{BrowserAction, BrowserPort, BrowserTabs};
use std::{future::Future, pin::Pin, sync::Arc};
use tauri::AppHandle;

pub(super) fn port(app: &AppHandle) -> Option<Arc<dyn BrowserPort>> {
    browser::AVAILABLE.then(|| Arc::new(DesktopBrowser(app.clone())) as Arc<dyn BrowserPort>)
}

struct DesktopBrowser(AppHandle);

impl BrowserPort for DesktopBrowser {
    fn tabs(&self, project: &str, session: &str) -> Result<BrowserTabs, EngineError> {
        workflow::require_selection(&host(&self.0)?.store, project, session)?;
        Ok(tabs::summary(&self.0, project))
    }

    fn validate_address(&self, raw: &str) -> Result<(), EngineError> {
        tabs::address(raw).map(|_| ())
    }

    fn apply<'a>(
        &'a self,
        project: &'a str,
        session: &'a str,
        active: Option<&'a str>,
        action: BrowserAction,
    ) -> Pin<Box<dyn Future<Output = Result<(), EngineError>> + Send + 'a>> {
        Box::pin(async move {
            let expected = Some(tabs::Selection {
                project,
                session,
                active,
            });
            let command = match action {
                BrowserAction::Open { address } => {
                    return tabs::open(&self.0, project, tabs::address(&address)?, expected).await
                }
                BrowserAction::Back {} => tabs::Action::Back,
                BrowserAction::Reload {} => tabs::Action::Reload,
                BrowserAction::Select { id } => tabs::Action::Select { id },
                BrowserAction::Close { id } => tabs::Action::Close { id },
            };
            tabs::control(&self.0, expected, command).await.map(|_| ())
        })
    }
}
