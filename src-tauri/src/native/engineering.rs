//! Operator-approved, fixed local engineering operations.
use super::{host, research_api::workflow, NativeHost, ProviderRoute, Result};
use athena_core::{
    desktop::Started,
    engineering::{
        ExecutionRequest, ExecutionResult, ExecutionStatus, Invocation, PluginInfo, PluginPin,
        PluginState, Policy,
    },
    EngineError,
};
use athena_runtime::{
    engineering::{self, bot::Approver, ApprovalPreview, Preparation},
    Limits,
};
use athena_storage::{
    publication::{Publication, Receipt},
    BoundModel,
};
use athena_tooling::{
    freecad, measure_rc_low_pass,
    plugins::{
        discovery::Availability,
        matrix::{support_matrix, SupportMatrix},
    },
    RcInput,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{future::Future, pin::Pin};
use tauri::AppHandle;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    FreecadBlock(freecad::Block),
    #[serde(rename_all = "camelCase")]
    RcLowPass {
        resistance_ohms: f64,
        capacitance_farads: f64,
        frequency_hz: f64,
    },
}

#[derive(Serialize)]
pub(crate) struct Published {
    files: Vec<Receipt>,
}

#[tauri::command]
pub(crate) async fn native_engineering_run(
    app: AppHandle,
    project_id: String,
    session_id: String,
    operation: Operation,
) -> Result<Published> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let (label, description) = match &operation {
        Operation::FreecadBlock(b) => (
            "Create and verify a FreeCAD block",
            format!("Create a {} × {} × {} mm block with a {} mm through-hole and verify the native and STEP files.\nProcess policy: {}",
                b.length, b.width, b.height, b.diameter, freecad::process_policy(std::env::consts::OS)),
        ),
        Operation::RcLowPass { resistance_ohms, capacitance_farads, frequency_hz } => (
            "Measure an RC low-pass filter",
            format!("Run ngspice at {frequency_hz} Hz with {resistance_ohms} Ω and {capacitance_farads} F."),
        ),
    };
    workflow::confirm(
        &app,
        format!("{description}\nPublish the result in the selected project?"),
    )
    .await?;
    let task = workflow::start(&app, &owner, &project_id, &session_id, label)?;
    let result = async {
        let key = &task.run;
        let check = || {
            if task.cancel.is_cancelled() {
                return Err(athena_core::EngineError::new("cancelled", "Engineering operation cancelled."));
            }
            workflow::require_selection(&owner.store, &project_id, &session_id)
        };
        let files = match operation {
            Operation::FreecadBlock(block) => {
                let part = freecad::create_block(block, true, task.cancel.clone()).await?;
                check()?;
                let report = part.report.to_string();
                owner.store.publish_bundle(&project_id, None, &[
                    Publication {
                        name: &format!("part-{key}.FCStd"), media_type: "application/x-extension-fcstd", bytes: &part.document
                    },
                    Publication {
                        name: &format!("part-{key}.step"), media_type: "model/step", bytes: &part.step
                    },
                    Publication {
                        name: &format!("part-{key}.json"), media_type: "application/json", bytes: report.as_bytes()
                    },
                ])?
            }
            Operation::RcLowPass { resistance_ohms, capacitance_farads, frequency_hz } => {
                let input = RcInput { resistance_ohms, capacitance_farads, frequency_hz };
                let measurement = measure_rc_low_pass(input, true, task.cancel.clone()).await?;
                check()?;
                let report = json!({
                    "format": "athena-ngspice-rc-low-pass", "version": 1, "runId": key, "measurement": measurement
                }).to_string();
                let receipt = owner.store.publish(
                    &project_id, &format!("rc-low-pass-{key}.json"), "application/json", None, report.as_bytes()
                )?;
                vec![receipt]
            }
        };
        Ok(Published { files })
    }.await;
    workflow::finish(&app, &project_id, &task, label, result)
}

#[tauri::command]
pub(crate) fn native_engineering_catalog(
    app: AppHandle,
    project_id: String,
    session_id: String,
    query: Option<String>,
) -> Result<Vec<PluginInfo>> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    engineering::list(&owner.store, &project_id, query.as_deref())
}

#[tauri::command]
pub(crate) async fn native_engineering_configure(
    app: AppHandle,
    project_id: String,
    session_id: String,
    plugin: PluginPin,
    revision: u64,
    enabled: bool,
) -> Result<Policy> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let current = engineering::inspect(&owner.store, &project_id, &plugin.id)?;
    if current.manifest.plugin != plugin {
        return Err(EngineError::new(
            "engineering_plugin_changed",
            "Review the current plugin before enabling it.",
        ));
    }
    if enabled {
        workflow::confirm(
            &app,
            format!(
                "Enable {} {} for this project? Each local process will require separate approval.",
                current.manifest.name, plugin.version
            ),
        )
        .await?;
        workflow::require_selection(&owner.store, &project_id, &session_id)?;
    }
    engineering::configure(&owner.store, &project_id, &plugin, revision, enabled)
}

#[derive(Clone, Copy, Serialize)]
enum ToolState {
    Installed,
    NotInstalled,
    Unsupported,
    Verified,
    PermissionRequired,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolStatus<'a> {
    name: &'a str,
    plugin_id: Option<String>,
    states: Vec<ToolState>,
    diagnostic: &'static str,
}

#[derive(Serialize)]
struct ExecutionView {
    #[serde(flatten)]
    result: ExecutionResult,
    state: Option<ToolState>,
}

impl From<ExecutionResult> for ExecutionView {
    fn from(result: ExecutionResult) -> Self {
        use ExecutionStatus::*;
        let state = match result.status {
            ApprovalRequired => Some(ToolState::PermissionRequired),
            Running => Some(ToolState::Running),
            Completed => Some(ToolState::Completed),
            Failed | Interrupted | TimedOut => Some(ToolState::Failed),
            Cancelled => Some(ToolState::Cancelled),
            Queued | Preparing | Cancelling => None,
        };
        Self { result, state }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlatformStatus {
    support_matrix: SupportMatrix,
    tools: Vec<ToolStatus<'static>>,
    executions: Vec<ExecutionView>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum StatusResponse {
    History(Vec<ExecutionResult>),
    Platform(PlatformStatus),
}

#[tauri::command]
pub(crate) async fn native_engineering_status(
    app: AppHandle,
    project_id: String,
    session_id: String,
    platform_details: Option<bool>,
) -> Result<StatusResponse> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    if platform_details != Some(true) {
        return owner
            .store
            .engineering_executions(&project_id, &session_id)
            .map(StatusResponse::History);
    }

    let matrix = support_matrix(
        &owner.store.engineering_environment_root(),
        &Default::default(),
    )
    .await?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let catalog = engineering::list(&owner.store, &project_id, None)?;
    let tools = matrix
        .tools
        .iter()
        .map(|(&name, tool)| {
            let probe = &tool.host_discovery;
            let mut states = match probe.availability {
                Availability::Ready => vec![ToolState::Installed, ToolState::Verified],
                Availability::NotInstalled => vec![ToolState::NotInstalled],
                Availability::Unsupported => vec![ToolState::Unsupported],
            };
            if probe.availability == Availability::Ready
                && catalog.iter().any(|info| {
                    Some(&info.manifest.plugin.id) == tool.plugin_id.as_ref()
                        && info.state == PluginState::PermissionRequired
                })
            {
                states.push(ToolState::PermissionRequired);
            }
            ToolStatus {
                name,
                plugin_id: tool.plugin_id.clone(),
                states,
                diagnostic: probe.reason,
            }
        })
        .collect();
    let executions = owner
        .store
        .engineering_executions(&project_id, &session_id)?
        .into_iter()
        .map(ExecutionView::from)
        .collect();
    Ok(StatusResponse::Platform(PlatformStatus {
        support_matrix: matrix,
        tools,
        executions,
    }))
}

#[tauri::command]
pub(crate) async fn native_engineering_submit(
    app: AppHandle,
    project_id: String,
    session_id: String,
    invocation: Invocation,
) -> Result<ExecutionResult> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let task = owner.reserve(&session_id)?;
    let request = ExecutionRequest {
        project_id: project_id.clone(),
        session_id: session_id.clone(),
        run_id: task.run.clone(),
        bot_id: None,
        invocation,
    };
    let prepared = match engineering::prepare(&owner.store, request)? {
        Preparation::Recorded(result) => return Ok(*result),
        Preparation::Approval(prepared) => prepared,
    };
    let approver = DesktopApprover(app.clone());
    approver.confirm(prepared.preview()).await?;
    let approval = prepared.approve();
    let label = "Run the approved engineering tool";
    let journal = owner.store.journal();
    let mut emit = super::emit_to_native(app.clone());
    emit(
        &project_id,
        &journal.begin_run(&session_id, &task.run, label)?,
    );
    let result = engineering::execute(&owner.store, *prepared, approval, &task.cancel).await;
    match result {
        Ok(result) if result.status != ExecutionStatus::Completed => {
            let kind = if result.status == ExecutionStatus::Cancelled {
                "run.cancelled"
            } else {
                "run.failed"
            };
            emit(
                &project_id,
                &journal.finish(
                    &session_id,
                    &task.run,
                    kind,
                    &json!({"code":result.error_code}),
                )?,
            );
            Ok(result)
        }
        result => workflow::finish(&app, &project_id, &task, label, result),
    }
}

pub(super) struct DesktopApprover(AppHandle);

impl Approver for DesktopApprover {
    fn confirm(
        &self,
        preview: ApprovalPreview<'_>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        let request = preview.request;
        let project = request.project_id.clone();
        let session = request.session_id.clone();
        let invocation = &request.invocation;
        let inputs = preview
            .inputs
            .iter()
            .map(|receipt| {
                format!(
                    "{} v{} SHA-256 {}",
                    receipt.name, receipt.version, receipt.sha256
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let message = format!("{} / {} v{}\nPlugin SHA-256 {}\nParameters: {}\nInputs: {}\nRuntime: {} ({})\nDeadline: {} ms\nRequest SHA-256 {}\n\nRun this local process and publish its verified outputs in the selected project?",
            invocation.tool_id, invocation.plugin.id, invocation.plugin.version, invocation.plugin.sha256,
            invocation.parameters, inputs, preview.environment.executable_version, preview.environment.process_policy,
            preview.timeout_ms, preview.approval_sha256);
        Box::pin(async move {
            let owner = host(&self.0)?;
            workflow::require_selection(&owner.store, &project, &session)?;
            workflow::confirm(&self.0, message).await?;
            workflow::require_selection(&owner.store, &project, &session)
        })
    }
}

impl NativeHost {
    pub(super) async fn prepare_engineering_chat(
        &self,
        project: &str,
        session: &str,
        prompt: &str,
    ) -> Result<(ProviderRoute, BoundModel, Limits)> {
        self.store.require_session_lead(project, session, None)?;
        let limits = Limits::default();
        if prompt.trim().is_empty() || prompt.len() > limits.max_context_bytes {
            return Err(EngineError::new(
                "engineering_chat_input",
                "Provide a bounded research request.",
            ));
        }
        let mut route = self.active_provider()?;
        let selected = self.session_model(&route, project, session)?;
        if !selected.tools || !route.model_tools(&selected.model).await? {
            return Err(EngineError::new(
                "unsupported_capability",
                "The selected provider model must support tool calling.",
            ));
        }
        route.prepare_model(&selected).await?;
        Ok((route, selected, limits))
    }
}

#[tauri::command]
pub(crate) async fn native_engineering_chat(
    app: AppHandle,
    project_id: String,
    session_id: String,
    prompt: String,
) -> Result<Started> {
    let owner = host(&app)?;
    workflow::require_selection(&owner.store, &project_id, &session_id)?;
    let (route, selected, limits) = owner
        .prepare_engineering_chat(&project_id, &session_id, &prompt)
        .await?;
    let task =
        owner.reserve_for_provider(&route, &session_id, 1, Some((&project_id, &selected)))?;
    owner
        .start_run(
            project_id,
            task,
            super::RunSpec {
                route,
                model: selected.model,
                limits,
                chat_tools: Vec::new(),
                target: super::RunTarget::Engineering {
                    prompt,
                    approver: DesktopApprover(app.clone()),
                },
            },
            super::emit_to_native(app),
        )
        .await
}
