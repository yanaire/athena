//! Project-scoped admission, exact operator approval, execution and publication.
use athena_core::{
    engineering::{
        ExecutionRequest, ExecutionResult, ExecutionStatus, PluginInfo, PluginPin, PluginState,
        Policy, Tool,
    },
    EngineError,
};
use athena_storage::{engineering::Claim, publication::Publication, DesktopStore};
use athena_tooling::plugins::{
    self, Execution, ExecutionAdapter, InstallSource, InstalledAdapter, Plugin,
};
use serde::Serialize;
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub mod bot;
pub use athena_core::engineering::ApprovalPreview;
// Trusted host integrations share the launcher's policy and receipt types.
pub use athena_tooling::plugins::{policy, process};

const MAX_INPUT: usize = 4 << 20;
type Result<T> = std::result::Result<T, EngineError>;

pub enum Preparation {
    Recorded(Box<ExecutionResult>),
    Approval(Box<Prepared>),
}

/// Holds the adapter lease until the exact approval is consumed or declined.
pub struct Prepared {
    result: ExecutionResult,
    intent: String,
    tool: &'static Tool,
    policy: Policy,
    adapter: InstalledAdapter,
    timeout: Duration,
    input: Option<Vec<u8>>,
}

/// Constructed by a trusted host after its operator has reviewed the preview.
pub struct Approval(String);

impl Prepared {
    pub fn preview(&self) -> ApprovalPreview<'_> {
        ApprovalPreview {
            request: &self.result.request,
            approval_sha256: &self.result.approval_sha256,
            inputs: &self.result.inputs,
            environment: &self.result.environment,
            tool: self.tool,
            timeout_ms: self.timeout.as_millis() as u64,
        }
    }

    pub fn approve(&self) -> Approval {
        Approval(self.result.approval_sha256.clone())
    }
}

fn error(code: &'static str, message: &'static str) -> EngineError {
    EngineError::new(code, message)
}

fn bounded_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn hash(value: &impl Serialize) -> Result<String> {
    serde_json::to_vec(value)
        .map(|bytes| plugins::sha256(&bytes))
        .map_err(|_| {
            error(
                "engineering_invalid_request",
                "The engineering request could not be pinned.",
            )
        })
}

fn info(store: &DesktopStore, project: &str, plugin: &'static Plugin) -> Result<PluginInfo> {
    let manifest = plugin.manifest();
    let policy = store.engineering_policy(project, &manifest.plugin.id)?;
    let (state, diagnostic, environment) = if !plugin.supported() {
        (
            PluginState::Unsupported,
            unsupported_platform_diagnostic(std::env::consts::OS).into(),
            None,
        )
    } else {
        match plugin.installed(&store.engineering_environment_root()) {
            Err(err) => (PluginState::Failed, err.message, None),
            Ok(None) => (
                PluginState::NotInstalled,
                "Install and verify the pinned local runtime first.".into(),
                None,
            ),
            Ok(Some(adapter)) => {
                let (state, message) = match &policy {
                    None => (
                        PluginState::Installed,
                        "Installed. Enable this version for the project.",
                    ),
                    Some(policy) if policy.plugin != manifest.plugin => (
                        PluginState::Disabled,
                        "The project pins another revision. Review and enable this version.",
                    ),
                    Some(policy) if !policy.enabled => {
                        (PluginState::Disabled, "Disabled in this project.")
                    }
                    Some(_) => (
                        PluginState::PermissionRequired,
                        "Each local execution requires approval of its exact request.",
                    ),
                };
                (state, message.into(), Some(adapter.environment()))
            }
        }
    };
    Ok(PluginInfo {
        manifest: manifest.clone(),
        state,
        diagnostic,
        policy,
        environment,
    })
}

fn unsupported_platform_diagnostic(platform: &str) -> &'static str {
    if platform == "windows" {
        "The engineering plugin SDK's OS process isolation is unsupported on Windows."
    } else {
        "The platform process policy is unavailable."
    }
}

pub fn list(store: &DesktopStore, project: &str, query: Option<&str>) -> Result<Vec<PluginInfo>> {
    store.require_project(project)?;
    let query = query.unwrap_or_default().trim();
    if query.len() > 128 || query.chars().any(char::is_control) {
        return Err(error(
            "engineering_invalid_query",
            "Use a short plugin or tool search phrase.",
        ));
    }
    let query = query.to_lowercase();
    plugins::list()
        .filter(|plugin| {
            let manifest = plugin.manifest();
            [
                manifest.plugin.id.as_str(),
                &manifest.name,
                &manifest.category,
            ]
            .iter()
            .any(|field| field.to_lowercase().contains(&query))
                || manifest.tools.iter().any(|tool| tool_matches(tool, &query))
        })
        .map(|plugin| info(store, project, plugin))
        .collect()
}

fn tool_matches(tool: &Tool, query: &str) -> bool {
    tool.id.contains(query) || tool.description.to_lowercase().contains(query)
}

pub fn inspect(store: &DesktopStore, project: &str, id: &str) -> Result<PluginInfo> {
    info(store, project, plugins::by_id(id)?)
}

pub async fn install(
    store: &DesktopStore,
    project: &str,
    id: &str,
    source: InstallSource<'_>,
    cancel: &CancellationToken,
) -> Result<PluginInfo> {
    store.require_project(project)?;
    let plugin = plugins::by_id(id)?;
    plugin
        .install(&store.engineering_environment_root(), source, cancel)
        .await?;
    info(store, project, plugin)
}

pub fn configure(
    store: &DesktopStore,
    project: &str,
    pin: &PluginPin,
    revision: u64,
    enabled: bool,
) -> Result<Policy> {
    let plugin = plugins::pinned(pin)?;
    let _installed = if enabled {
        Some(
            plugin
                .installed(&store.engineering_environment_root())?
                .ok_or_else(not_installed)?,
        )
    } else {
        None
    };
    store.configure_engineering(project, pin, revision, enabled)
}

pub fn remove(store: &DesktopStore, project: &str, pin: &PluginPin) -> Result<bool> {
    store.require_project(project)?;
    plugins::pinned(pin)?.remove(&store.engineering_environment_root())
}

fn not_installed() -> EngineError {
    error(
        "engineering_not_installed",
        "Install and verify this plugin's local environment first.",
    )
}

pub fn prepare(store: &DesktopStore, request: ExecutionRequest) -> Result<Preparation> {
    store.require_writable_session(&request.project_id, &request.session_id)?;
    let invocation = &request.invocation;
    if !bounded_id(&invocation.idempotency_key)
        || !bounded_id(&request.run_id)
        || invocation.inputs.len() > 1
    {
        return Err(error(
            "engineering_invalid_request",
            "Use a bounded execution identity and at most one pinned input.",
        ));
    }
    let intent = hash(&(
        &request.project_id,
        &request.session_id,
        &request.bot_id,
        invocation,
    ))?;
    if let Some(result) = store.engineering_replay(&request, &intent)? {
        return Ok(Preparation::Recorded(Box::new(result)));
    }
    let plugin = plugins::pinned(&invocation.plugin)?;
    let tool = plugin.tool(&invocation.tool_id)?;
    plugins::validate_parameters(tool, &invocation.parameters)?;
    let timeout_ms = invocation.timeout_ms.unwrap_or(tool.resources.timeout_ms);
    if !(1..=tool.resources.timeout_ms).contains(&timeout_ms) {
        return Err(error(
            "engineering_invalid_timeout",
            "The execution deadline exceeds the tool policy.",
        ));
    }
    let policy = store
        .engineering_policy(&request.project_id, &invocation.plugin.id)?
        .filter(|p| p.enabled && p.plugin == invocation.plugin)
        .ok_or_else(|| {
            error(
                "engineering_disabled",
                "Enable the exact plugin revision for this project first.",
            )
        })?;
    let adapter = plugin
        .installed(&store.engineering_environment_root())?
        .ok_or_else(not_installed)?;
    let environment = adapter.environment();
    let mut inputs = Vec::new();
    let input = match (
        tool.input_media_type.as_deref(),
        invocation.inputs.as_slice(),
    ) {
        (None, []) => None,
        (Some(media_type), [input]) => {
            if !bounded_publication_name(&input.name)
                || input.version == 0
                || !is_digest(&input.sha256)
            {
                return Err(error(
                    "engineering_invalid_input",
                    "Use a simple project publication name, version and SHA-256.",
                ));
            }
            let (receipt, bytes) =
                store.publication(&request.project_id, &input.name, input.version)?;
            if receipt.sha256 != input.sha256
                || receipt.media_type != media_type
                || bytes.is_empty()
                || bytes.len() > MAX_INPUT
            {
                return Err(error(
                    "engineering_input_changed",
                    "The publication differs from its requested digest, media type or size limit.",
                ));
            }
            inputs.push(receipt);
            Some(bytes)
        }
        _ => {
            return Err(error(
                "engineering_invalid_input",
                "Provide the exact publication inputs declared by the tool.",
            ))
        }
    };
    let approval_sha256 = hash(&(&request, &environment, &inputs, &policy, timeout_ms))?;
    let result = ExecutionResult {
        execution_id: uuid::Uuid::new_v4().to_string(),
        request,
        approval_sha256,
        status: ExecutionStatus::ApprovalRequired,
        duration_ms: None,
        environment,
        structured_content: None,
        inputs,
        files: vec![],
        surfaces: vec![],
        verification: vec![],
        log: None,
        execution_receipt: None,
        error_code: None,
    };
    Ok(Preparation::Approval(Box::new(Prepared {
        result,
        intent,
        policy,
        tool,
        adapter,
        input,
        timeout: Duration::from_millis(timeout_ms),
    })))
}

fn bounded_publication_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 180
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn is_digest(sha: &str) -> bool {
    sha.len() == 64
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub async fn execute(
    store: &DesktopStore,
    prepared: Prepared,
    approval: Approval,
    cancel: &CancellationToken,
) -> Result<ExecutionResult> {
    let Prepared {
        mut result,
        intent,
        tool,
        policy,
        adapter,
        timeout,
        input,
    } = prepared;
    if approval.0 != result.approval_sha256 {
        return Err(error(
            "engineering_approval_changed",
            "The approval differs from the prepared tool, parameters, inputs or environment.",
        ));
    }
    if cancel.is_cancelled() {
        return Err(error(
            "cancelled",
            "Engineering execution was cancelled before starting.",
        ));
    }
    let _slot = store.engineering_slot()?;
    result.status = ExecutionStatus::Running;
    if let Claim::Recorded(recorded) = store.claim_engineering(&result, &intent, &policy)? {
        return Ok(*recorded);
    }
    let started = Instant::now();
    let (output, receipt) = process::with_execution_receipt(async {
        let execution_cancel = cancel.child_token();
        let action = adapter.execute(Execution {
            tool,
            parameters: &result.request.invocation.parameters,
            input: input.as_deref(),
            timeout,
            cancel: &execution_cancel,
        });
        tokio::pin!(action);
        tokio::select! {
            biased;
            outcome = &mut action => outcome,
            _ = cancel.cancelled() => {
                execution_cancel.cancel();
                let _ = action.await;
                Err(error("cancelled", "Engineering execution was cancelled."))
            }
            _ = tokio::time::sleep(timeout) => {
                execution_cancel.cancel();
                let _ = action.await;
                Err(error("tool_timeout", "Engineering execution exceeded its deadline."))
            }
        }
    })
    .await;
    result.execution_receipt = receipt.map(Box::new);
    result.duration_ms = Some(started.elapsed().as_millis() as u64);
    match output {
        Ok(outcome) if !cancel.is_cancelled() => {
            result.log = Some(outcome.log);
            result.structured_content = Some(outcome.data);
            result.verification = outcome.verification;
            if result.verification.iter().all(|check| check.passed) {
                result.status = ExecutionStatus::Completed;
                let names: Vec<_> = outcome
                    .files
                    .iter()
                    .map(|artifact| {
                        format!("engineering-{}-{}", result.execution_id, artifact.file.name)
                    })
                    .collect();
                let publications: Vec<_> = outcome
                    .files
                    .iter()
                    .zip(&names)
                    .map(|(file, name)| {
                        (
                            Publication {
                                name,
                                media_type: &file.file.media_type,
                                bytes: &file.bytes,
                            },
                            file.file.surface,
                        )
                    })
                    .collect();
                store.finish_engineering(&mut result, &publications)?;
                return Ok(result);
            }
            result.status = ExecutionStatus::Failed;
            result.error_code = Some("engineering_verification_failed".into());
        }
        Ok(_) => {
            result.status = ExecutionStatus::Cancelled;
            result.error_code = Some("cancelled".into());
        }
        Err(error) => {
            result.status = match error.code {
                "cancelled" => ExecutionStatus::Cancelled,
                "tool_timeout" => ExecutionStatus::TimedOut,
                _ => ExecutionStatus::Failed,
            };
            result.error_code = Some(error.code.into());
        }
    }
    store.finish_engineering(&mut result, &[])?;
    Ok(result)
}

/// Compact model-facing response keeps bytes and raw process output on the host.
fn tool_result(result: &ExecutionResult) -> serde_json::Value {
    json!({"executionId":result.execution_id,"status":result.status,"data":result.structured_content,
        "files":result.files,"verification":result.verification,"errorCode":result.error_code})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_catalog_reports_unsupported_isolation() {
        assert!(unsupported_platform_diagnostic("windows").contains("unsupported on Windows"));
        if cfg!(windows) {
            assert!(plugins::list().all(|plugin| !plugin.supported()));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires ngspice and the platform's engineering process policy"]
    async fn approved_execution_publishes_only_verified_surfaces() {
        use athena_core::engineering::{Invocation, SurfaceKind};

        let executable = std::env::var_os("ATHENA_TEST_NGSPICE").expect("ngspice test binary");
        let root = tempfile::tempdir().unwrap();
        let store =
            DesktopStore::open(&root.path().join("private/workspace.sqlite"), None).unwrap();
        store.create_project("p", "Project").unwrap();
        store.create_session("p", "s", "Session").unwrap();
        let cancel = CancellationToken::new();
        let plugin = install(
            &store,
            "p",
            "ngspice",
            InstallSource::Executable(std::path::Path::new(&executable)),
            &cancel,
        )
        .await
        .unwrap()
        .manifest
        .plugin;
        configure(&store, "p", &plugin, 0, true).unwrap();
        let request = || ExecutionRequest {
            project_id: "p".into(),
            session_id: "s".into(),
            run_id: "engineering-fixture".into(),
            bot_id: None,
            invocation: Invocation {
                plugin: plugin.clone(),
                tool_id: "rc_analysis".into(),
                parameters: json!({"resistanceOhms":1000.0,"capacitanceFarads":1e-6}),
                inputs: vec![],
                timeout_ms: Some(10_000),
                idempotency_key: "fixture".into(),
            },
        };
        let prepared = || match prepare(&store, request()).unwrap() {
            Preparation::Approval(prepared) => *prepared,
            Preparation::Recorded(_) => panic!("Unexpected prior execution"),
        };
        assert_eq!(
            execute(&store, prepared(), Approval("0".repeat(64)), &cancel)
                .await
                .unwrap_err()
                .code,
            "engineering_approval_changed"
        );
        assert!(store.engineering_executions("p", "s").unwrap().is_empty());
        let prepared = prepared();
        let preview = prepared.preview();
        assert_eq!(preview.request.invocation.plugin, plugin);
        assert_eq!(preview.timeout_ms, 10_000);
        assert!(preview.inputs.is_empty());
        assert!(preview
            .environment
            .process_policy
            .starts_with("fixed_arguments_"));
        assert_eq!(prepared.result.status, ExecutionStatus::ApprovalRequired);
        let approval = prepared.approve();
        store
            .journal()
            .begin_run("s", "engineering-fixture", "Test engineering execution")
            .unwrap();
        let result = execute(&store, prepared, approval, &cancel).await.unwrap();
        assert_eq!(
            result.status,
            ExecutionStatus::Completed,
            "{:?} {:?}",
            result.error_code,
            result.verification
        );
        assert_eq!(
            result
                .surfaces
                .iter()
                .map(|surface| surface.kind)
                .collect::<Vec<_>>(),
            [
                SurfaceKind::Circuit,
                SurfaceKind::ScientificSignal,
                SurfaceKind::DataTable,
                SurfaceKind::Circuit,
                SurfaceKind::Json,
            ]
        );
        assert!(result.verification.iter().all(|check| check.passed));
        for surface in &result.surfaces {
            let (receipt, _) = store
                .publication("p", &surface.artifact.name, surface.artifact.version)
                .unwrap();
            assert_eq!(receipt, surface.artifact);
        }
        let log = serde_json::to_value(result.log.as_ref().unwrap()).unwrap();
        assert_eq!(log.as_object().unwrap().len(), 3);
        assert!(tool_result(&result).get("log").is_none());
    }
}
