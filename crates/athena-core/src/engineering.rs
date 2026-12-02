//! Versioned wire contract for executable engineering plugins.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub mod process;

pub const SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    NativeRust,
    Wasi,
    ManagedPython,
    LocalProcess,
    McpStdio,
    McpStreamableHttp,
    ApplicationSdk,
    ComputerUse,
    RemoteCompute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    LocalProcess,
    ReadProjectArtifact,
    PublishProjectArtifact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceKind {
    Json,
    DataTable,
    Chart,
    ScientificSignal,
    MedicalImaging,
    Circuit,
    Cad3d,
    Mesh,
    ScientificField,
    TrainingDashboard,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputFile {
    pub name: String,
    pub media_type: String,
    pub surface: SurfaceKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Resources {
    pub cpu_threads: u16,
    pub memory_mib: u32,
    pub gpu_required: bool,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tool {
    pub id: String,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Value,
    pub input_media_type: Option<String>,
    pub outputs: Vec<OutputFile>,
    pub permissions: Vec<Permission>,
    pub resources: Resources,
    pub verification: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginPin {
    pub id: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u16,
    pub plugin: PluginPin,
    pub name: String,
    pub description: String,
    pub category: String,
    pub publisher: String,
    pub license: String,
    pub platforms: Vec<String>,
    pub architectures: Vec<String>,
    pub runtime: RuntimeKind,
    pub runtime_requirements: Vec<String>,
    pub dependencies: BTreeMap<String, String>,
    pub executable_discovery: String,
    pub installation: String,
    pub associated_skills: Vec<String>,
    pub tools: Vec<Tool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    Available,
    NotInstalled,
    Installed,
    Ready,
    Disabled,
    Unsupported,
    DependencyMissing,
    PermissionRequired,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    pub plugin: PluginPin,
    pub revision: u64,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub manifest: Manifest,
    pub state: PluginState,
    pub diagnostic: String,
    pub policy: Option<Policy>,
    pub environment: Option<Environment>,
}

/// Exact project-relative input. The active host supplies the project identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactPin {
    pub name: String,
    pub version: u64,
    pub sha256: String,
}

/// Native publication wire shape shared with the existing store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Receipt {
    pub project: String,
    pub name: String,
    pub version: u64,
    pub media_type: String,
    pub session: Option<String>,
    pub run: Option<String>,
    pub sha256: String,
    pub size: usize,
}

/// This portion of a request may come from a model or renderer. It carries no grant.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invocation {
    pub plugin: PluginPin,
    pub tool_id: String,
    pub parameters: Value,
    pub inputs: Vec<ArtifactPin>,
    pub timeout_ms: Option<u64>,
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRequest {
    pub project_id: String,
    pub session_id: String,
    pub run_id: String,
    pub bot_id: Option<String>,
    pub invocation: Invocation,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPreview<'a> {
    pub request: &'a ExecutionRequest,
    pub approval_sha256: &'a str,
    pub inputs: &'a [Receipt],
    pub environment: &'a Environment,
    pub tool: &'a Tool,
    pub timeout_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Queued,
    Preparing,
    ApprovalRequired,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    TimedOut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Environment {
    pub runtime: RuntimeKind,
    pub platform: String,
    pub architecture: String,
    pub backend: String,
    pub process_policy: String,
    pub executable_version: String,
    pub executable_sha256: String,
    pub packages: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Surface {
    pub kind: SurfaceKind,
    pub artifact: Receipt,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub metric: String,
    pub actual: f64,
    pub expected: f64,
    pub absolute_tolerance: f64,
    pub passed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProcessLog {
    pub stdout_sha256: String,
    pub stderr_sha256: String,
    pub exit_code: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionResult {
    pub execution_id: String,
    pub request: ExecutionRequest,
    pub approval_sha256: String,
    pub status: ExecutionStatus,
    pub duration_ms: Option<u64>,
    pub environment: Environment,
    pub structured_content: Option<Value>,
    pub inputs: Vec<Receipt>,
    pub files: Vec<Receipt>,
    pub surfaces: Vec<Surface>,
    pub verification: Vec<Verification>,
    pub log: Option<ProcessLog>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_receipt: Option<Box<process::ExecutionReceipt>>,
    pub error_code: Option<String>,
}

/// Generate types for both directions of the native engineering bridge.
#[derive(JsonSchema)]
#[serde(untagged)]
pub enum EngineeringPayload<'a> {
    Manifest(Manifest),
    PluginInfo(PluginInfo),
    Invocation(Invocation),
    Approval(ApprovalPreview<'a>),
    ExecutionResult(ExecutionResult),
}

pub fn schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<EngineeringPayload>()
}

#[cfg(test)]
mod tests {
    #[test]
    fn published_engineering_schema_matches_the_wire() {
        let published: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/engineering/engineering-v1.schema.json"
        ))
        .unwrap();
        assert_eq!(serde_json::to_value(super::schema()).unwrap(), published);
    }
}
