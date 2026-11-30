//! Model discovery and exact host-mediated engineering calls.
use super::{prepare, tool_result, ApprovalPreview, Preparation};
use athena_core::{
    engineering::{ExecutionRequest, Invocation, PluginState},
    EngineError, ToolCall, ToolDefinition,
};
use athena_storage::DesktopStore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{future::Future, pin::Pin};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub trait Approver: Sync {
    fn confirm(
        &self,
        preview: ApprovalPreview<'_>,
    ) -> Pin<Box<dyn Future<Output = Result<(), EngineError>> + Send + '_>>;
}

#[derive(Clone, Copy)]
pub struct Access<'a> {
    pub store: &'a DesktopStore,
    pub project: &'a str,
    pub approver: &'a dyn Approver,
}

pub(crate) const SEARCH: &str = "engineering_search";
pub(crate) const DESCRIBE: &str = "engineering_describe";
pub(crate) const EXECUTE: &str = "engineering_execute";

pub(crate) const INSTRUCTIONS: &str = "For an engineering experiment, use engineering_search to find enabled tools, then engineering_describe to retrieve the exact input schema and plugin pin. Submit only those exact inputs to engineering_execute. The operator must approve each local process. Cite the resulting pinned publications and verification. Never invent an output.";

pub(crate) struct Scope<'a> {
    pub session: &'a str,
    pub run: &'a str,
    pub bot: &'a str,
    pub round: usize,
    pub deadline: Instant,
    pub cancel: &'a CancellationToken,
}

pub(crate) fn definitions() -> [ToolDefinition; 3] {
    let definition = |name: &str, description: &str, parameters| ToolDefinition {
        name: name.into(),
        description: description.into(),
        parameters,
    };
    [
        definition(SEARCH, "Find installed, project-enabled engineering tools without launching them.",
            json!({"type":"object","properties":{"query":{"type":"string","maxLength":128}},"required":["query"],"additionalProperties":false})),
        definition(DESCRIBE, "Get an exact tool schema and plugin version for a discovered engineering tool.",
            json!({"type":"object","properties":{"pluginId":{"type":"string"},"toolId":{"type":"string"}},"required":["pluginId","toolId"],"additionalProperties":false})),
        definition(EXECUTE, "Request operator approval and execute one typed project tool. Supply the pin and schema returned by engineering_describe.",
            json!({"type":"object","properties":{
                "plugin":{"type":"object","properties":{"id":{"type":"string"},"version":{"type":"string"},"sha256":{"type":"string"}},"required":["id","version","sha256"],"additionalProperties":false},
                "toolId":{"type":"string"},
                "parameters":{"type":"object"},
                "inputs":{"type":"array","maxItems":1,"items":{"type":"object","properties":{"name":{"type":"string"},"version":{"type":"integer"},"sha256":{"type":"string"}},"required":["name","version","sha256"],"additionalProperties":false}}
            },"required":["plugin","toolId","parameters","inputs"],"additionalProperties":false})),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Describe {
    plugin_id: String,
    tool_id: String,
}

fn parse<T: serde::de::DeserializeOwned>(call: &ToolCall) -> Result<T, EngineError> {
    serde_json::from_value(call.arguments.clone()).map_err(|_| {
        EngineError::new(
            "engineering_invalid_arguments",
            "Use the arguments from the engineering tool schema.",
        )
    })
}

fn enabled(state: PluginState) -> bool {
    matches!(state, PluginState::PermissionRequired | PluginState::Ready)
}

impl Access<'_> {
    pub(crate) fn available(self) -> Result<bool, EngineError> {
        Ok(super::list(self.store, self.project, None)?
            .iter()
            .any(|p| enabled(p.state)))
    }

    pub(crate) async fn call(
        self,
        call: &ToolCall,
        scope: Scope<'_>,
    ) -> Result<Value, EngineError> {
        match call.name.as_str() {
            SEARCH => {
                let search: Search = parse(call)?;
                let results: Vec<_> = super::list(self.store, self.project, Some(&search.query))?
                    .into_iter()
                    .filter(|plugin| enabled(plugin.state))
                    .flat_map(|plugin| {
                        let id = &plugin.manifest.plugin.id;
                        plugin.manifest.tools.iter().map(|tool| {
                            json!({"pluginId":id,"toolId":tool.id,"description":tool.description})
                        }).collect::<Vec<_>>()
                    })
                    .take(32)
                    .collect();
                Ok(json!({"tools":results}))
            }
            DESCRIBE => {
                let describe: Describe = parse(call)?;
                let info = super::inspect(self.store, self.project, &describe.plugin_id)?;
                let tool = info
                    .manifest
                    .tools
                    .iter()
                    .find(|tool| tool.id == describe.tool_id);
                if let Some(tool) = tool.filter(|_| enabled(info.state)) {
                    Ok(json!({"plugin":info.manifest.plugin,"tool":tool}))
                } else {
                    Err(EngineError::new(
                        "engineering_tool_not_found",
                        "No enabled engineering tool matches this request.",
                    ))
                }
            }
            EXECUTE => {
                if call.arguments.as_object().is_none_or(|v| {
                    v.len() != 4
                        || !["plugin", "toolId", "parameters", "inputs"]
                            .iter()
                            .all(|key| v.contains_key(*key))
                }) {
                    return Err(EngineError::new(
                        "engineering_invalid_arguments",
                        "Supply the exact plugin pin, tool, parameters and input pins.",
                    ));
                }
                let mut args = call.arguments.clone();
                args["idempotencyKey"] = json!(athena_tooling::plugins::sha256(
                    format!("{}:{}:{}", scope.run, scope.round, call.id).as_bytes()
                ));
                let mut invocation: Invocation = serde_json::from_value(args).map_err(|_| {
                    EngineError::new(
                        "engineering_invalid_arguments",
                        "Use the engineering invocation contract.",
                    )
                })?;
                let plugin = athena_tooling::plugins::pinned(&invocation.plugin)?;
                let tool = plugin.tool(&invocation.tool_id)?;
                let remaining = scope.deadline.saturating_duration_since(Instant::now());
                invocation.timeout_ms =
                    Some((remaining.as_millis() as u64).min(tool.resources.timeout_ms));
                let request = ExecutionRequest {
                    project_id: self.project.into(),
                    session_id: scope.session.into(),
                    run_id: scope.run.into(),
                    bot_id: Some(scope.bot.into()),
                    invocation,
                };
                let result = match prepare(self.store, request)? {
                    Preparation::Recorded(result) => *result,
                    Preparation::Approval(prepared) => {
                        self.approver.confirm(prepared.preview()).await?;
                        let approval = prepared.approve();
                        super::execute(self.store, *prepared, approval, scope.cancel).await?
                    }
                };
                Ok(tool_result(&result))
            }
            _ => Err(EngineError::new(
                "tool_denied",
                "The tool is unavailable to this run.",
            )),
        }
    }
}
