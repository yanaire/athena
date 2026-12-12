//! Engineering tools available to an ordinary T3 conversation. Only this host
//! chooses the runtime, executable, plugin revision, run ID and output paths.
use athena_core::{
    engineering::{ExecutionRequest, ExecutionStatus, Invocation, PluginState},
    EngineError,
};
use athena_runtime::{
    chat_tools::{
        approval::{ApprovalBroker, ApprovalFuture, ApprovalRequest, Decision},
        dispatch, freecad, ngspice, Access, Scope, Tool,
    },
    engineering as sdk, CancellationToken,
};
use athena_storage::DesktopStore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

mod python_cad;
pub(crate) mod setup;

type Result<T> = std::result::Result<T, EngineError>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    plugin_id: String,
    tool_id: String,
    parameters: Value,
    source: Option<crate::chat::Selection>,
}

// Discovery never borrows a caller's ability to approve a run.
struct Discovery;
impl ApprovalBroker for Discovery {
    fn decide<'a>(&'a self, _: &'a ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async { Ok(Decision::Deny) })
    }
}

type LocalTool = (&'static str, Box<dyn Tool>);

fn local_tools(
    store: &DesktopStore,
    project: &str,
    approval: Arc<dyn ApprovalBroker>,
) -> Result<Vec<LocalTool>> {
    let mut tools: Vec<LocalTool> = Vec::new();
    if python_cad::available() {
        tools.push((
            "python_cad",
            Box::new(python_cad::BoxTool(approval.clone())),
        ));
    }
    if athena_tooling::freecad::require_installation().is_ok() {
        tools.extend(freecad::tools(approval.clone()).map(|tool| ("freecad", tool)));
    }
    // A registered or disabled ngspice pin takes precedence over the system
    // installation. Never fall back to a different binary for that project.
    let system = ngspice::tools(approval);
    if !system.is_empty() {
        let sdk = sdk::inspect(store, project, "ngspice")?;
        if sdk.policy.is_none() && sdk.state == PluginState::NotInstalled {
            tools.extend(system.into_iter().map(|tool| ("ngspice", tool)));
        }
    }
    Ok(tools)
}

fn tool_id(name: &str) -> &str {
    if name == python_cad::NAME {
        "box"
    } else {
        name
    }
}

fn enabled(state: PluginState) -> bool {
    matches!(state, PluginState::Ready | PluginState::PermissionRequired)
}

pub(crate) fn catalog(store: &DesktopStore, project: &str) -> Result<Value> {
    let mut tools = vec![];
    let mut unavailable = vec![];
    let mut plugins = vec![];
    for (plugin_id, tool) in local_tools(store, project, Arc::new(Discovery))? {
        let def = tool.definition();
        tools.push(json!({"pluginId":plugin_id, "toolId":tool_id(&def.name),
            "description":def.description, "parameters":def.parameters}));
    }
    for plugin_id in ["python_cad", "freecad"] {
        if !tools.iter().any(|t| t["pluginId"] == plugin_id) {
            unavailable.push(json!({"pluginId":plugin_id,"state":"not_installed"}));
        }
    }
    for entry in sdk::list(store, project, None)? {
        plugins.push(setup::describe(&entry));
        let plugin = entry.manifest.plugin;
        if !enabled(entry.state) {
            if !tools.iter().any(|t| t["pluginId"] == plugin.id) {
                unavailable.push(json!({"pluginId":plugin.id,"state":entry.state}));
            }
            continue;
        }
        // A plugin may receive one explicit, pinned selection.
        for tool in entry.manifest.tools.iter().filter(|t| {
            matches!(
                t.input_media_type.as_deref(),
                None | Some("text/csv" | "model/step")
            )
        }) {
            tools.push(json!({"pluginId":plugin.id, "toolId":tool.id,
                "description":tool.description,"parameters":tool.input_schema,"sourceType":tool.input_media_type}));
        }
    }
    Ok(json!({"tools":tools, "unavailable":unavailable,"plugins":plugins}))
}

pub(crate) fn preview(store: &DesktopStore, project: &str, input: &Value) -> Result<String> {
    let invalid = || {
        EngineError::new(
            "engineering_invalid_request",
            "Use the parameters of an available tool in the current catalog.",
        )
    };
    let selection: Selection = serde_json::from_value(input.clone()).map_err(|_| invalid())?;
    if !selection.parameters.is_object() || input.to_string().len() > 6000 {
        return Err(invalid());
    }
    let catalog = catalog(store, project)?;
    let def = catalog["tools"]
        .as_array()
        .and_then(|tools| {
            tools
                .iter()
                .find(|t| t["pluginId"] == selection.plugin_id && t["toolId"] == selection.tool_id)
        })
        .ok_or_else(invalid)?;
    let source = match (def["sourceType"].as_str(), selection.source.as_ref()) {
        (Some(media), Some(source)) if media == source.media_type.media() => {
            let r = source.receipt(store, project, "chat")?;
            format!(
                "\n선택한 원본 {media} v{} · {}바이트 · SHA-256 {}",
                r.version, r.size, r.sha256
            )
        }
        (None, None) => String::new(),
        _ => return Err(invalid()),
    };
    let args = &selection.parameters;
    let details = match (selection.plugin_id.as_str(), selection.tool_id.as_str()) {
        ("python_cad", "box") => {
            let [x, y, z] = python_cad::dimensions(args)?;
            format!("상자 {x} × {y} × {z} mm · STL 형상과 치수를 저장합니다.")
        }
        ("freecad", name) => {
            freecad::validate_input(name, args)?;
            "FreeCAD 형상과 검증 기록을 저장합니다.".to_owned()
        }
        ("ngspice", ngspice::NAME) => {
            ngspice::parameters(args)?;
            "로컬 회로 시뮬레이션 결과를 저장합니다.".to_owned()
        }
        (id, op) => {
            let info = sdk::inspect(store, project, id)?;
            let plugin = athena_tooling::plugins::pinned(&info.manifest.plugin)?;
            athena_tooling::plugins::validate_parameters(plugin.tool(op)?, args)?;
            let env = info.environment.ok_or_else(invalid)?;
            let policy = info.policy.ok_or_else(invalid)?;
            format!(
                "{} · {} · {}\n{} · 설정 v{} · SHA-256 {}",
                info.manifest.name,
                info.manifest.plugin.version,
                def["description"].as_str().unwrap_or_default(),
                env.executable_version,
                policy.revision,
                env.executable_sha256
            )
        }
    };
    Ok(format!(
        "공학 플러그인을 실행할까요?\n{} · {}\n{}\n{}{source}",
        selection.plugin_id, selection.tool_id, details, args
    ))
}

pub(crate) async fn execute(
    store: &DesktopStore,
    project: &str,
    session: &str,
    input: Value,
    approval: Arc<dyn ApprovalBroker>,
    cancel: &CancellationToken,
) -> Result<Value> {
    let selection: Selection = serde_json::from_value(input).map_err(|_| {
        EngineError::new(
            "engineering_invalid_request",
            "Use pluginId, toolId and parameters from the catalog.",
        )
    })?;
    let id = Uuid::new_v4().to_string();
    let scope = Scope {
        store,
        project,
        session,
        run: &id,
        cancel,
        deadline: Instant::now() + Duration::from_secs(300),
    };
    scope.check_approval_scope(approval.as_ref())?;
    for (plugin_id, tool) in local_tools(store, project, approval.clone())? {
        let definition = tool.definition();
        if selection.plugin_id != plugin_id || selection.tool_id != tool_id(&definition.name) {
            continue;
        }
        if selection.source.is_some() {
            return Err(EngineError::new(
                "engineering_invalid_request",
                "This operation does not take a file.",
            ));
        }
        let receipt = dispatch::execute(
            Access {
                store,
                project,
                tools: &[tool],
            },
            dispatch::Invocation {
                session,
                run: &id,
                name: &definition.name,
                arguments: &selection.parameters,
            },
            cancel,
            scope.deadline,
        )
        .await?;
        return Ok(json!({
            "summary":format!("{plugin_id} · {} completed",selection.tool_id),
            "data":receipt.result,"artifacts":receipt.editions,
        }));
    }
    execute_sdk(scope, selection, approval.as_ref()).await
}

// The SDK owns an atomic publication transaction and verifies the environment
// and project policy again at execution, after the exact approval is consumed.
async fn execute_sdk(
    scope: Scope<'_>,
    selection: Selection,
    approval: &dyn ApprovalBroker,
) -> Result<Value> {
    let store = scope.store;
    let info = sdk::inspect(store, scope.project, &selection.plugin_id)?;
    if !enabled(info.state)
        || !info.manifest.tools.iter().any(|t| {
            t.id == selection.tool_id
                && t.input_media_type.as_deref()
                    == selection.source.as_ref().map(|s| s.media_type.media())
        })
    {
        return Err(EngineError::new(
            "engineering_unavailable",
            "Choose an enabled tool from the current project catalog.",
        ));
    }
    let mut inputs = Vec::new();
    if let Some(selected) = selection.source {
        selected.receipt(store, scope.project, scope.session)?;
        inputs.push(selected.pin());
    }
    let request = ExecutionRequest {
        project_id: scope.project.into(),
        session_id: scope.session.into(),
        run_id: scope.run.into(),
        bot_id: None,
        invocation: Invocation {
            plugin: info.manifest.plugin,
            tool_id: selection.tool_id.clone(),
            parameters: selection.parameters,
            inputs,
            timeout_ms: None,
            idempotency_key: scope.run.into(),
        },
    };
    let sdk::Preparation::Approval(prepared) = sdk::prepare(store, request)? else {
        return Err(EngineError::new(
            "engineering_duplicate",
            "Unexpected reused engineering run ID.",
        ));
    };
    let preview = prepared.preview();
    scope
        .approve(
            approval,
            "engineering_execute",
            &json!(preview.request.invocation),
            json!(preview),
            format!(
                "Run {} · {} ({}) and save the verified results in this project?",
                info.manifest.name, selection.tool_id, preview.environment.executable_version
            ),
        )
        .await?;
    scope.check_approval_scope(approval)?;
    let grant = prepared.approve();
    let journal = store.journal();
    journal.begin_tool_run(scope.session, scope.run, "engineering_execute")?;
    let outcome = sdk::execute(store, *prepared, grant, scope.cancel).await;
    match outcome {
        Ok(receipt) if receipt.status == ExecutionStatus::Completed => {
            journal.complete(
                scope.session,
                scope.run,
                &[],
                &json!({"workflowReceipt":{"editions":receipt.files}}),
            )?;
            Ok(json!({
                "summary":format!("{} · {} completed", info.manifest.name,selection.tool_id),
                "data":receipt.structured_content, "verification":receipt.verification,
                "artifacts":receipt.files,
            }))
        }
        failure => {
            let error = match failure {
                Err(error) => error,
                Ok(result) if result.status == ExecutionStatus::Cancelled => {
                    EngineError::new("cancelled", "Engineering run cancelled.")
                }
                Ok(result) => EngineError::new(
                    "engineering_failed",
                    result
                        .error_code
                        .unwrap_or_else(|| "Engineering verification failed.".into()),
                ),
            };
            let kind = if error.code == "cancelled" {
                "run.cancelled"
            } else {
                "run.failed"
            };
            journal.finish(scope.session, scope.run, kind, &json!({"code":error.code}))?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests;
