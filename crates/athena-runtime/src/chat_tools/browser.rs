//! Narrow browser operations implemented by the trusted host that owns the live tabs.
use super::{approval::ApprovalBroker, Call, Output, Scope, Tool};
use athena_core::{EngineError, ToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{future::Future, pin::Pin, sync::Arc};

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BrowserAction {
    Open { address: String },
    Back {},
    Reload {},
    Select { id: String },
    Close { id: String },
}

pub trait BrowserPort: Send + Sync {
    /// Only opaque tab IDs and bounded, untrusted page titles may be returned.
    fn tabs(&self, project: &str, session: &str) -> Result<BrowserTabs, EngineError>;
    fn validate_address(&self, address: &str) -> Result<(), EngineError>;
    /// Recheck project and the expected active tab when applying the approved action.
    fn apply<'a>(
        &'a self,
        project: &'a str,
        session: &'a str,
        active: Option<&'a str>,
        action: BrowserAction,
    ) -> Pin<Box<dyn Future<Output = Result<(), EngineError>> + Send + 'a>>;
}

#[derive(Default, Serialize)]
pub struct BrowserTabs {
    pub active: Option<String>,
    pub tabs: Vec<BrowserTab>,
}

#[derive(Serialize)]
pub struct BrowserTab {
    pub id: String,
    pub title: String,
}

pub fn tools(port: Arc<dyn BrowserPort>, approval: Arc<dyn ApprovalBroker>) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ReadPage(port.clone())),
        Box::new(Navigate(port, approval)),
    ]
}

struct ReadPage(Arc<dyn BrowserPort>);
struct Navigate(Arc<dyn BrowserPort>, Arc<dyn ApprovalBroker>);

fn invalid() -> EngineError {
    EngineError::new("invalid_arguments", "Use the declared browser arguments.")
}

impl Tool for ReadPage {
    fn max_calls_per_run(&self) -> usize {
        4
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "current_browser_page".into(),
            description: "Read the actual title of the current Athena Browser page. Set listTabs to true only when tab IDs are needed.".into(),
            parameters: json!({"type":"object","properties":{"listTabs":{"type":"boolean"}},"additionalProperties":false}),
        }
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Query {
                #[serde(default)]
                list_tabs: bool,
            }
            let args: Query = serde_json::from_value(arguments.clone()).map_err(|_| invalid())?;
            scope.check_active()?;
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
            let state = self.0.tabs(scope.project, scope.session)?;
            let result = if args.list_tabs {
                json!(state)
            } else {
                let current = state
                    .tabs
                    .iter()
                    .find(|tab| Some(&tab.id) == state.active.as_ref() && !tab.title.is_empty())
                    .ok_or_else(|| {
                        EngineError::new(
                            "browser_page_unavailable",
                            "Select a browser page with a displayed title first.",
                        )
                    })?;
                json!({"title":current.title})
            };
            Ok(Output {
                result,
                artifacts: vec![],
            })
        })
    }
}

impl Tool for Navigate {
    fn max_calls_per_run(&self) -> usize {
        4
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "browser_navigate".into(),
            description: "Open an explicit HTTP(S) address in a new Athena tab, go back, reload, select or close a tab. Requires operator approval.".into(),
            parameters: json!({"type":"object","required":["kind"],"properties":{"kind":{"type":"string","enum":["open","back","reload","select","close"]},"address":{"type":"string","description":"Required for open."},"id":{"type":"string","description":"Required for select or close. Use an ID from current_browser_page with listTabs."}},"additionalProperties":false}),
        }
    }

    fn call<'a>(&'a self, arguments: &'a Value, scope: Scope<'a>) -> Call<'a> {
        Box::pin(async move {
            let action: BrowserAction =
                serde_json::from_value(arguments.clone()).map_err(|_| invalid())?;
            scope.check_active()?;
            scope
                .store
                .require_writable_session(scope.project, scope.session)?;
            let before = self.0.tabs(scope.project, scope.session)?;
            match &action {
                BrowserAction::Open { address } => self.0.validate_address(address)?,
                BrowserAction::Select { id } | BrowserAction::Close { id }
                    if !before.tabs.iter().any(|tab| tab.id == *id) =>
                {
                    return Err(invalid())
                }
                BrowserAction::Back {} | BrowserAction::Reload {} if before.active.is_none() => {
                    return Err(EngineError::new(
                        "browser_page_unavailable",
                        "Select a browser tab first.",
                    ))
                }
                _ => (),
            }
            scope
                .approve(
                    self.1.as_ref(),
                    "browser_navigate",
                    arguments,
                    json!({"activeTab":before.active}),
                    format!("Allow this browser action in the selected project?\n\n{arguments}"),
                )
                .await?;
            scope.check_approval_scope(self.1.as_ref())?;
            self.0
                .apply(
                    scope.project,
                    scope.session,
                    before.active.as_deref(),
                    action,
                )
                .await?;
            Ok(Output {
                result: json!({"dispatched":true}),
                artifacts: vec![],
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chat_tools::approval::{ApprovalFuture, ApprovalRequest, Decision},
        CancellationToken,
    };
    use athena_storage::DesktopStore;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::{Duration, Instant};

    struct Host(AtomicUsize);
    impl BrowserPort for Host {
        fn tabs(&self, project: &str, session: &str) -> Result<BrowserTabs, EngineError> {
            assert_eq!(project, "study");
            assert_eq!(session, "work");
            Ok(BrowserTabs {
                active: Some("tab".into()),
                tabs: vec![BrowserTab {
                    id: "tab".into(),
                    title: "Public title".into(),
                }],
            })
        }
        fn validate_address(&self, _: &str) -> Result<(), EngineError> {
            unreachable!()
        }
        fn apply<'a>(
            &'a self,
            _: &'a str,
            session: &'a str,
            active: Option<&'a str>,
            action: BrowserAction,
        ) -> Pin<Box<dyn Future<Output = Result<(), EngineError>> + Send + 'a>> {
            assert_eq!(active, Some("tab"));
            assert_eq!(session, "work");
            assert!(matches!(action, BrowserAction::Reload {}));
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(Ok(())))
        }
    }

    struct Operator(Decision);
    impl ApprovalBroker for Operator {
        fn decide<'a>(&'a self, request: &'a ApprovalRequest) -> ApprovalFuture<'a> {
            assert_eq!(request.subject, json!({"activeTab":"tab"}));
            assert_eq!(request.arguments, json!({"kind":"reload"}));
            Box::pin(std::future::ready(Ok(self.0)))
        }
    }

    #[tokio::test]
    async fn a_headless_caller_can_read_the_title_and_only_dispatch_approved_browser_commands() {
        let dir = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&dir.path().join("private/test.db"), None).unwrap();
        store.create_project("study", "Study").unwrap();
        store.create_session("study", "work", "Work").unwrap();
        let port = Arc::new(Host(AtomicUsize::new(0)));
        let cancel = CancellationToken::new();
        let scope = || Scope {
            store: &store,
            project: "study",
            session: "work",
            run: "browser",
            cancel: &cancel,
            deadline: Instant::now() + Duration::from_secs(1),
        };
        let registered = tools(port.clone(), Arc::new(Operator(Decision::Deny)));
        assert_eq!(
            registered[0]
                .call(&json!({}), scope())
                .await
                .unwrap()
                .result,
            json!({"title":"Public title"})
        );
        for bad in [
            json!({"kind":"reload","address":"extra"}),
            json!({"kind":"select","id":"other"}),
            json!({"kind":"script","source":"unsupported"}),
        ] {
            assert!(registered[1].call(&bad, scope()).await.is_err());
        }
        let action = json!({"kind":"reload"});
        assert_eq!(
            registered[1]
                .call(&action, scope())
                .await
                .err()
                .unwrap()
                .code,
            "approval_declined"
        );
        assert_eq!(port.0.load(Ordering::SeqCst), 0);
        let allowed = tools(port.clone(), Arc::new(Operator(Decision::Approve)));
        assert_eq!(
            allowed[1].call(&action, scope()).await.unwrap().result,
            json!({"dispatched":true})
        );
        assert_eq!(port.0.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_model_can_navigate_and_read_repeatedly_until_each_browser_budget_is_used() {
        use crate::{chat_tools::Access, run_project_with_tools, Limits, RunInput};
        use athena_core::{ModelDelta, ModelRequest, Provider, ToolCall, TurnEnd, Usage};

        struct Model(AtomicUsize);
        #[async_trait::async_trait]
        impl Provider for Model {
            fn id(&self) -> &str {
                "fixture"
            }

            async fn stream(
                &self,
                request: &ModelRequest,
                emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
            ) -> Result<TurnEnd, EngineError> {
                let round = self.0.fetch_add(1, Ordering::Relaxed);
                let available = |tool: &str| request.tools.iter().any(|def| def.name == tool);
                assert_eq!(available("browser_navigate"), round < 7);
                assert_eq!(available("current_browser_page"), round < 8);
                let tool_calls = if round < 8 {
                    let (name, arguments) = if round.is_multiple_of(2) {
                        ("browser_navigate", json!({"kind":"reload"}))
                    } else {
                        ("current_browser_page", json!({}))
                    };
                    vec![ToolCall {
                        id: format!("call-{round}"),
                        name: name.into(),
                        arguments,
                    }]
                } else {
                    emit(ModelDelta::Text("Browsed.".into()))?;
                    Vec::new()
                };
                Ok(TurnEnd {
                    tool_calls,
                    usage: Usage::default(),
                })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = DesktopStore::open(&dir.path().join("private/test.db"), None).unwrap();
        store.create_project("study", "Study").unwrap();
        store.create_session("study", "work", "Work").unwrap();
        let port = Arc::new(Host(AtomicUsize::new(0)));
        let tools = tools(port.clone(), Arc::new(Operator(Decision::Approve)));
        let model = Model(AtomicUsize::new(0));
        run_project_with_tools(
            Access {
                store: &store,
                project: "study",
                tools: &tools,
            },
            &model,
            RunInput {
                session: "work",
                run: "run",
                model: "fixture",
                prompt: "Navigate and inspect the page in multiple steps",
            },
            &Limits {
                max_rounds: 9,
                ..Limits::default()
            },
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(model.0.load(Ordering::Relaxed), 9);
        assert_eq!(port.0.load(Ordering::Relaxed), 4);
    }
}
