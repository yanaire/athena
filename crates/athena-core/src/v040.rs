//! Shared v0.4.0 wire contracts. Call `validate()` on incoming records before use.
#![forbid(unsafe_code)]

use crate::engineering::{ExecutionStatus, SurfaceKind};
use crate::surface::{is_valid_sha256, VerificationLevel};
use crate::EngineError;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

fn nonempty(field: &str, value: &str) -> Result<(), EngineError> {
    if value.trim().is_empty() {
        return Err(EngineError::new(
            "empty_field",
            format!("{field} is blank."),
        ));
    }
    Ok(())
}

fn optional_text(field: &str, value: &Option<String>) -> Result<(), EngineError> {
    if let Some(value) = value {
        nonempty(field, value)?;
    }
    Ok(())
}

fn positive_version(version: u64) -> Result<(), EngineError> {
    if version == 0 {
        return Err(EngineError::new(
            "invalid_version",
            "Versions start at one.",
        ));
    }
    Ok(())
}

fn sha256(value: &str) -> Result<(), EngineError> {
    if !is_valid_sha256(value) {
        return Err(EngineError::new(
            "invalid_digest",
            "Expected a 64-digit lowercase hexadecimal SHA-256.",
        ));
    }
    Ok(())
}

fn same_project(parent: &str, child: &str) -> Result<(), EngineError> {
    if parent != child {
        return Err(EngineError::new(
            "cross_project_reference",
            "Referenced record belongs to a different project.",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceRef {
    pub project_id: String,
    pub workspace_id: String,
    pub schema_version: u16,
}

impl WorkspaceRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("project_id", &self.project_id)?;
        nonempty("workspace_id", &self.workspace_id)?;
        positive_version(self.schema_version.into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceTab {
    pub tab_id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    /// Project-relative identifier when this tab displays a resource.
    pub resource_ref: Option<String>,
    pub pinned: bool,
    pub closable: bool,
    pub dirty: bool,
}

impl WorkspaceTab {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("tab_id", &self.tab_id)?;
        nonempty("project_id", &self.project_id)?;
        nonempty("kind", &self.kind)?;
        nonempty("title", &self.title)?;
        optional_text("resource_ref", &self.resource_ref)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PanelSlot {
    ActivityBar,
    Explorer,
    Workspace,
    Inspector,
    Execution,
    StatusBar,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PanelRef {
    pub panel_id: String,
    pub slot: PanelSlot,
    pub collapsed: bool,
    #[schemars(range(min = 0.0, max = 1.0))]
    pub size_ratio: f64,
    pub dock_group: Option<String>,
}

impl PanelRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("panel_id", &self.panel_id)?;
        optional_text("dock_group", &self.dock_group)?;
        if !(0.0..=1.0).contains(&self.size_ratio) {
            return Err(EngineError::new(
                "invalid_size_ratio",
                "Panel size ratio must be between zero and one.",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectionContext {
    pub project_id: String,
    pub artifact_id: String,
    pub artifact_version: u64,
    pub sha256: String,
    pub source_kind: String,
    /// Ordered bounds in the selected source's units (e.g. seconds for a signal).
    pub range: Option<[f64; 2]>,
    #[serde(default)]
    pub channels: Vec<String>,
    /// Zero-based slice index in the selected volume.
    pub slice: Option<u64>,
    pub passage: Option<String>,
    pub graph_node_id: Option<String>,
    pub manuscript_section: Option<String>,
    pub provenance: ProvenanceRef,
}

impl SelectionContext {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("project_id", &self.project_id)?;
        nonempty("artifact_id", &self.artifact_id)?;
        positive_version(self.artifact_version)?;
        sha256(&self.sha256)?;
        nonempty("source_kind", &self.source_kind)?;
        if let Some([start, end]) = self.range {
            if !start.is_finite() || !end.is_finite() || start > end {
                return Err(EngineError::new(
                    "invalid_range",
                    "Selection bounds must be finite and ordered.",
                ));
            }
        }
        for channel in &self.channels {
            nonempty("channel", channel)?;
        }
        optional_text("passage", &self.passage)?;
        optional_text("graph_node_id", &self.graph_node_id)?;
        optional_text("manuscript_section", &self.manuscript_section)?;
        self.provenance.validate_for_project(&self.project_id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRef {
    pub project_id: String,
    pub artifact_id: String,
    pub version: u64,
    pub sha256: String,
    pub media_type: String,
    pub size_bytes: u64,
    pub verification_level: VerificationLevel,
}

impl ArtifactRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("project_id", &self.project_id)?;
        nonempty("artifact_id", &self.artifact_id)?;
        positive_version(self.version)?;
        sha256(&self.sha256)?;
        nonempty("media_type", &self.media_type)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfacePlacement {
    Inline,
    Workspace,
    Inspector,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceRef {
    pub surface_id: String,
    pub placement: SurfacePlacement,
    pub kind: SurfaceKind,
    pub plugin_id: Option<String>,
    pub artifact: Option<ArtifactRef>,
}

impl SurfaceRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("surface_id", &self.surface_id)?;
        optional_text("plugin_id", &self.plugin_id)?;
        if let Some(artifact) = &self.artifact {
            artifact.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilityRef {
    pub capability_id: String,
    pub scope: String,
    pub version: String,
    pub read_only: bool,
}

impl CapabilityRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("capability_id", &self.capability_id)?;
        nonempty("scope", &self.scope)?;
        nonempty("version", &self.version)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginRef {
    pub plugin_id: String,
    pub version: String,
    pub manifest_sha256: String,
    pub enabled: bool,
}

impl PluginRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("plugin_id", &self.plugin_id)?;
        nonempty("version", &self.version)?;
        sha256(&self.manifest_sha256)
    }
}

/// The host must authenticate any referenced grant before executing the tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolInvocation {
    pub invocation_id: String,
    pub project_id: String,
    pub plugin_id: Option<String>,
    pub tool_name: String,
    pub arguments: Value,
    pub grant: Option<PermissionGrant>,
    pub selection: Option<SelectionContext>,
}

impl ToolInvocation {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("invocation_id", &self.invocation_id)?;
        nonempty("project_id", &self.project_id)?;
        optional_text("plugin_id", &self.plugin_id)?;
        nonempty("tool_name", &self.tool_name)?;
        if let Some(grant) = &self.grant {
            same_project(&self.project_id, &grant.project_id)?;
            grant.validate()?;
        }
        if let Some(selection) = &self.selection {
            same_project(&self.project_id, &selection.project_id)?;
            selection.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionReceipt {
    pub receipt_id: String,
    pub invocation_id: String,
    pub project_id: String,
    pub status: ExecutionStatus,
    pub started_at: String,
    pub finished_at: String,
    pub output_digests: Vec<String>,
    pub exit_code: Option<i32>,
    pub summary: String,
    pub provenance: ProvenanceRef,
}

impl ExecutionReceipt {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("receipt_id", &self.receipt_id)?;
        nonempty("invocation_id", &self.invocation_id)?;
        nonempty("project_id", &self.project_id)?;
        nonempty("started_at", &self.started_at)?;
        nonempty("finished_at", &self.finished_at)?;
        for digest in &self.output_digests {
            sha256(digest)?;
        }
        self.provenance.validate_for_project(&self.project_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComputeTargetKind {
    LocalCpu,
    LocalGpu,
    SshHost,
    SlurmCluster,
    RemoteGpuServer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputeTarget {
    pub target_id: String,
    pub kind: ComputeTargetKind,
    #[serde(deserialize_with = "require_host_key_verification")]
    #[schemars(with = "bool", extend("const" = true))]
    host_key_verification_required: bool,
}

fn require_host_key_verification<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom(
            "Host key verification is required.",
        ))
    }
}

impl ComputeTarget {
    pub fn new(target_id: impl Into<String>, kind: ComputeTargetKind) -> Result<Self, EngineError> {
        let target = Self {
            target_id: target_id.into(),
            kind,
            host_key_verification_required: true,
        };
        target.validate()?;
        Ok(target)
    }

    pub fn host_key_verification_required(&self) -> bool {
        self.host_key_verification_required
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("target_id", &self.target_id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobRef {
    pub job_id: String,
    pub project_id: String,
    pub target_id: String,
    pub remote_job_id: Option<String>,
    pub state: ExecutionStatus,
}

impl JobRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("job_id", &self.job_id)?;
        nonempty("project_id", &self.project_id)?;
        nonempty("target_id", &self.target_id)?;
        optional_text("remote_job_id", &self.remote_job_id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotebookRef {
    pub notebook_id: String,
    pub project_id: String,
    pub version: u64,
    pub sha256: String,
    pub kernel_id: Option<String>,
}

impl NotebookRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("notebook_id", &self.notebook_id)?;
        nonempty("project_id", &self.project_id)?;
        positive_version(self.version)?;
        sha256(&self.sha256)?;
        optional_text("kernel_id", &self.kernel_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KernelRuntimeKind {
    Wasi,
    LocalPython,
    Jupyter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KernelRef {
    pub kernel_id: String,
    pub language: String,
    pub runtime_kind: KernelRuntimeKind,
    pub executable_path: Option<String>,
    pub version: Option<String>,
}

impl KernelRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("kernel_id", &self.kernel_id)?;
        nonempty("language", &self.language)?;
        optional_text("executable_path", &self.executable_path)?;
        optional_text("version", &self.version)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PermissionGrant {
    pub grant_id: String,
    pub project_id: String,
    pub capability: CapabilityRef,
    pub single_use: bool,
    pub issued_at: String,
    pub expires_at: Option<String>,
    pub scope_digest: Option<String>,
}

impl PermissionGrant {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("grant_id", &self.grant_id)?;
        nonempty("project_id", &self.project_id)?;
        nonempty("issued_at", &self.issued_at)?;
        optional_text("expires_at", &self.expires_at)?;
        if let Some(digest) = &self.scope_digest {
            sha256(digest)?;
        }
        self.capability.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvenanceRef {
    pub source_kind: String,
    pub source_id: String,
    pub project_id: String,
    pub digest: Option<String>,
    pub tool_version: Option<String>,
    pub seed: Option<u64>,
    pub recorded_at: Option<String>,
}

impl ProvenanceRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        nonempty("source_kind", &self.source_kind)?;
        nonempty("source_id", &self.source_id)?;
        nonempty("project_id", &self.project_id)?;
        if let Some(digest) = &self.digest {
            sha256(digest)?;
        }
        optional_text("tool_version", &self.tool_version)?;
        optional_text("recorded_at", &self.recorded_at)
    }

    fn validate_for_project(&self, project_id: &str) -> Result<(), EngineError> {
        same_project(project_id, &self.project_id)?;
        self.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReproductionManifest {
    pub schema_version: u16,
    pub bundle_id: String,
    pub project_id: String,
    pub created_at: String,
    pub dataset_digests: Vec<ArtifactRef>,
    pub artifact_digests: Vec<ArtifactRef>,
    /// Receipt IDs scoped to this project.
    pub execution_receipts: Vec<String>,
    pub environment_spec: BTreeMap<String, String>,
    #[schemars(extend("const" = false))]
    pub includes_secrets: bool,
}

impl ReproductionManifest {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.includes_secrets {
            return Err(EngineError::new(
                "manifest_includes_secrets",
                "Reproduction bundles must exclude secrets.",
            ));
        }
        positive_version(self.schema_version.into())?;
        nonempty("bundle_id", &self.bundle_id)?;
        nonempty("project_id", &self.project_id)?;
        nonempty("created_at", &self.created_at)?;
        for artifact in self.dataset_digests.iter().chain(&self.artifact_digests) {
            same_project(&self.project_id, &artifact.project_id)?;
            artifact.validate()?;
        }
        for receipt_id in &self.execution_receipts {
            nonempty("execution_receipt", receipt_id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::{from_value, json, to_value};
    use std::fmt::Debug;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn provenance() -> Value {
        json!({"sourceKind": "tool", "sourceId": "reader", "projectId": "p", "digest": SHA})
    }

    fn artifact() -> Value {
        json!({
            "projectId": "p", "artifactId": "signal", "version": 2, "sha256": SHA,
            "mediaType": "text/csv", "sizeBytes": 123, "verificationLevel": "integrity_verified"
        })
    }

    fn selection() -> Value {
        json!({
            "projectId": "p", "artifactId": "signal", "artifactVersion": 2, "sha256": SHA,
            "sourceKind": "signal", "range": [0.0, 1.5], "channels": ["EMG"],
            "provenance": provenance()
        })
    }

    fn capability() -> Value {
        json!({"capabilityId": "read", "scope": "project", "version": "1.0", "readOnly": true})
    }

    fn grant() -> Value {
        json!({
            "grantId": "g", "projectId": "p", "capability": capability(), "singleUse": true,
            "issuedAt": "2026-12-01T00:00:00Z", "scopeDigest": SHA
        })
    }

    fn invocation() -> Value {
        json!({
            "invocationId": "i", "projectId": "p", "toolName": "read",
            "arguments": {"columns": [0, 2]}, "grant": grant(), "selection": selection()
        })
    }

    fn receipt() -> Value {
        json!({
            "receiptId": "r", "invocationId": "i", "projectId": "p", "status": "completed",
            "startedAt": "2026-12-01T00:00:00Z", "finishedAt": "2026-12-01T00:00:01Z",
            "outputDigests": [SHA, SHA], "exitCode": 0, "summary": "Read two columns.",
            "provenance": provenance()
        })
    }

    fn manifest() -> Value {
        json!({
            "schemaVersion": 1, "bundleId": "bundle", "projectId": "p",
            "createdAt": "2026-12-01T00:00:00Z", "datasetDigests": [artifact()],
            "artifactDigests": [artifact()], "executionReceipts": ["r"],
            "environmentSpec": {"os": "linux"}, "includesSecrets": false
        })
    }

    /// Exercise wire round trips and each supplied required or optional text field.
    fn check_fields<T>(wire: Value, validate: fn(&T) -> Result<(), EngineError>, fields: &[&str])
    where
        T: Debug + PartialEq + Serialize + DeserializeOwned,
    {
        let valid: T = from_value(wire.clone()).unwrap();
        validate(&valid).unwrap();
        assert_eq!(from_value::<T>(to_value(&valid).unwrap()).unwrap(), valid);
        for &field in fields {
            let mut blank = wire.clone();
            blank[field] = json!(" \t");
            let invalid: T = from_value(blank).unwrap();
            assert_eq!(
                validate(&invalid).unwrap_err().code,
                "empty_field",
                "{field}"
            );
        }
    }

    #[test]
    fn workspace_and_tab_identifiers() {
        let workspace = json!({"projectId": "p", "workspaceId": "w", "schemaVersion": 1});
        check_fields(
            workspace.clone(),
            WorkspaceRef::validate,
            &["projectId", "workspaceId"],
        );
        let mut workspace: WorkspaceRef = from_value(workspace).unwrap();
        workspace.schema_version = 0;
        assert!(workspace.validate().is_err());
        check_fields(
            json!({
                "tabId": "t", "projectId": "p", "kind": "notebook", "title": "Analysis",
                "pinned": true, "closable": false, "dirty": true
            }),
            WorkspaceTab::validate,
            &["tabId", "projectId", "kind", "title", "resourceRef"],
        );
    }

    #[test]
    fn panel_slots_and_size_ratios() {
        for slot in [
            "activity_bar",
            "explorer",
            "workspace",
            "inspector",
            "execution",
            "status_bar",
        ] {
            let wire =
                json!({"panelId": "left", "slot": slot, "collapsed": false, "sizeRatio": 0.25});
            check_fields(wire.clone(), PanelRef::validate, &["panelId", "dockGroup"]);
            let mut panel: PanelRef = from_value(wire).unwrap();
            for ratio in [0.0, 1.0] {
                panel.size_ratio = ratio;
                panel.validate().unwrap();
            }
            for ratio in [-0.1, 1.1, f64::NAN, f64::INFINITY] {
                panel.size_ratio = ratio;
                assert_eq!(panel.validate().unwrap_err().code, "invalid_size_ratio");
            }
        }
    }

    #[test]
    fn selection_bounds_and_artifact_pin() {
        check_fields(
            selection(),
            SelectionContext::validate,
            &[
                "projectId",
                "artifactId",
                "sourceKind",
                "graphNodeId",
                "manuscriptSection",
                "passage",
            ],
        );
        let mut selected: SelectionContext = from_value(selection()).unwrap();
        selected.range = Some([0.0, 0.0]);
        selected.validate().unwrap();
        for bounds in [[2.0, 1.0], [f64::NAN, 0.0], [0.0, f64::INFINITY]] {
            selected.range = Some(bounds);
            assert_eq!(selected.validate().unwrap_err().code, "invalid_range");
        }
        selected.range = None;
        selected.artifact_version = 0;
        assert_eq!(selected.validate().unwrap_err().code, "invalid_version");
        selected.artifact_version = 1;
        selected.channels.push(" ".into());
        assert_eq!(selected.validate().unwrap_err().code, "empty_field");
        selected.channels.clear();
        selected.sha256.clear();
        assert_eq!(selected.validate().unwrap_err().code, "invalid_digest");
    }

    #[test]
    fn artifact_uses_existing_surface_verification_levels() {
        for level in [
            crate::surface::VerificationState::Published,
            VerificationLevel::IntegrityVerified,
            VerificationLevel::IndependentlyVerified,
            VerificationLevel::Rejected,
        ] {
            let mut wire = artifact();
            wire["verificationLevel"] = to_value(level).unwrap();
            check_fields(
                wire.clone(),
                ArtifactRef::validate,
                &["projectId", "artifactId", "mediaType"],
            );
            let mut decoded: ArtifactRef = from_value(wire).unwrap();
            assert_eq!(decoded.verification_level, level);
            decoded.version = 0;
            assert_eq!(decoded.validate().unwrap_err().code, "invalid_version");
        }
    }

    #[test]
    fn surfaces_validate_optional_artifacts_and_engineering_kinds() {
        for placement in ["inline", "workspace", "inspector"] {
            let wire = json!({"surfaceId": "s", "placement": placement, "kind": "data_table"});
            check_fields(
                wire.clone(),
                SurfaceRef::validate,
                &["surfaceId", "pluginId"],
            );
            let mut surface: SurfaceRef = from_value(wire).unwrap();
            assert_eq!(surface.kind, SurfaceKind::DataTable);
            let mut artifact: ArtifactRef = from_value(artifact()).unwrap();
            artifact.sha256 = "x".repeat(64);
            surface.artifact = Some(artifact);
            assert_eq!(surface.validate().unwrap_err().code, "invalid_digest");
        }
    }

    #[test]
    fn plugin_manifest_requires_a_full_canonical_sha256() {
        let wire =
            json!({"pluginId": "fft", "version": "2.0", "manifestSha256": SHA, "enabled": true});
        check_fields(wire.clone(), PluginRef::validate, &["pluginId", "version"]);
        let mut plugin: PluginRef = from_value(wire).unwrap();
        for invalid in [
            "".into(),
            "0".repeat(63),
            "0".repeat(65),
            "g".repeat(64),
            "é".repeat(32),
            SHA.to_uppercase(),
        ] {
            plugin.manifest_sha256 = invalid;
            assert_eq!(plugin.validate().unwrap_err().code, "invalid_digest");
        }
    }

    #[test]
    fn grants_validate_capabilities_and_optional_scope_digests() {
        check_fields(
            capability(),
            CapabilityRef::validate,
            &["capabilityId", "scope", "version"],
        );
        check_fields(
            grant(),
            PermissionGrant::validate,
            &["grantId", "projectId", "issuedAt", "expiresAt"],
        );
        let mut grant: PermissionGrant = from_value(grant()).unwrap();
        grant.scope_digest = None;
        grant.validate().unwrap();
        grant.scope_digest = Some("invalid".into());
        assert_eq!(grant.validate().unwrap_err().code, "invalid_digest");
        grant.scope_digest = None;
        grant.capability.capability_id.clear();
        assert_eq!(grant.validate().unwrap_err().code, "empty_field");
    }

    #[test]
    fn invocations_validate_the_grant_selection_and_nested_provenance() {
        check_fields(
            invocation(),
            ToolInvocation::validate,
            &["invocationId", "projectId", "pluginId", "toolName"],
        );
        for path in [
            "/grant/projectId",
            "/selection/projectId",
            "/selection/provenance/projectId",
        ] {
            let mut wire = invocation();
            *wire.pointer_mut(path).unwrap() = json!("p ");
            let request: ToolInvocation = from_value(wire).unwrap();
            assert_eq!(
                request.validate().unwrap_err().code,
                "cross_project_reference",
                "{path}"
            );
        }
        for path in [
            "/grant/scopeDigest",
            "/selection/sha256",
            "/selection/provenance/digest",
        ] {
            let mut wire = invocation();
            *wire.pointer_mut(path).unwrap() = json!("bad");
            let request: ToolInvocation = from_value(wire).unwrap();
            assert_eq!(
                request.validate().unwrap_err().code,
                "invalid_digest",
                "{path}"
            );
        }
        let mut request: ToolInvocation = from_value(invocation()).unwrap();
        request.grant = None;
        request.selection = None;
        request.validate().unwrap();
    }

    #[test]
    fn receipts_validate_each_output_and_scope_provenance_to_the_project() {
        check_fields(
            receipt(),
            ExecutionReceipt::validate,
            &[
                "receiptId",
                "invocationId",
                "projectId",
                "startedAt",
                "finishedAt",
            ],
        );
        let mut receipt: ExecutionReceipt = from_value(receipt()).unwrap();
        assert_eq!(receipt.status, ExecutionStatus::Completed);
        receipt.output_digests[1].clear();
        assert_eq!(receipt.validate().unwrap_err().code, "invalid_digest");
        receipt.output_digests.clear();
        receipt.provenance.project_id = "other".into();
        assert_eq!(
            receipt.validate().unwrap_err().code,
            "cross_project_reference"
        );
        receipt.provenance.project_id = receipt.project_id.clone();
        receipt.provenance.source_id.clear();
        assert_eq!(receipt.validate().unwrap_err().code, "empty_field");
    }

    #[test]
    fn every_compute_target_requires_explicit_host_key_verification() {
        for (kind, name) in [
            (ComputeTargetKind::LocalCpu, "local_cpu"),
            (ComputeTargetKind::LocalGpu, "local_gpu"),
            (ComputeTargetKind::SshHost, "ssh_host"),
            (ComputeTargetKind::SlurmCluster, "slurm_cluster"),
            (ComputeTargetKind::RemoteGpuServer, "remote_gpu_server"),
        ] {
            assert!(ComputeTarget::new(" ", kind).is_err());
            let target = ComputeTarget::new("target", kind).unwrap();
            assert!(target.host_key_verification_required());
            let mut wire =
                json!({"targetId": "target", "kind": name, "hostKeyVerificationRequired": true});
            assert_eq!(to_value(&target).unwrap(), wire);
            check_fields(wire.clone(), ComputeTarget::validate, &["targetId"]);
            for invalid in [json!(false), Value::Null, json!("true")] {
                wire["hostKeyVerificationRequired"] = invalid;
                assert!(from_value::<ComputeTarget>(wire.clone()).is_err());
            }
            wire.as_object_mut()
                .unwrap()
                .remove("hostKeyVerificationRequired");
            assert!(from_value::<ComputeTarget>(wire).is_err());
        }
        let schema = to_value(schemars::schema_for!(ComputeTarget)).unwrap();
        assert_eq!(
            schema["properties"]["hostKeyVerificationRequired"]["const"],
            true
        );
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("hostKeyVerificationRequired")));
    }

    #[test]
    fn jobs_support_local_and_remote_ids() {
        let wire = json!({"jobId": "job", "projectId": "p", "targetId": "cpu", "state": "queued"});
        check_fields(
            wire.clone(),
            JobRef::validate,
            &["jobId", "projectId", "targetId", "remoteJobId"],
        );
        let mut job: JobRef = from_value(wire).unwrap();
        job.remote_job_id = Some("123".into());
        job.validate().unwrap();
        assert_eq!(job.state, ExecutionStatus::Queued);
    }

    #[test]
    fn notebooks_pin_editions_and_kernel_runtimes() {
        let wire = json!({"notebookId": "notes", "projectId": "p", "version": 3, "sha256": SHA});
        check_fields(
            wire.clone(),
            NotebookRef::validate,
            &["notebookId", "projectId", "kernelId"],
        );
        let mut notebook: NotebookRef = from_value(wire).unwrap();
        notebook.version = 0;
        assert_eq!(notebook.validate().unwrap_err().code, "invalid_version");
        notebook.version = 1;
        notebook.sha256.clear();
        assert_eq!(notebook.validate().unwrap_err().code, "invalid_digest");
        for runtime in ["wasi", "local_python", "jupyter"] {
            let wire = json!({"kernelId": "kernel", "language": "python", "runtimeKind": runtime});
            check_fields(
                wire,
                KernelRef::validate,
                &["kernelId", "language", "executablePath", "version"],
            );
        }
    }

    #[test]
    fn provenance_has_an_optional_digest_and_seed() {
        check_fields(
            provenance(),
            ProvenanceRef::validate,
            &[
                "sourceKind",
                "sourceId",
                "projectId",
                "toolVersion",
                "recordedAt",
            ],
        );
        let mut provenance: ProvenanceRef = from_value(provenance()).unwrap();
        provenance.digest = None;
        provenance.seed = Some(0);
        provenance.validate().unwrap();
        provenance.digest = Some(String::new());
        assert_eq!(provenance.validate().unwrap_err().code, "invalid_digest");
    }

    #[test]
    fn manifest_rejects_secrets_and_invalid_bundle_or_receipt_ids() {
        check_fields(
            manifest(),
            ReproductionManifest::validate,
            &["projectId", "bundleId", "createdAt"],
        );
        let mut bundle: ReproductionManifest = from_value(manifest()).unwrap();
        bundle.includes_secrets = true;
        assert_eq!(
            bundle.validate().unwrap_err().code,
            "manifest_includes_secrets"
        );
        let schema = to_value(schemars::schema_for!(ReproductionManifest)).unwrap();
        assert_eq!(schema["properties"]["includesSecrets"]["const"], false);
        bundle.includes_secrets = false;
        bundle.execution_receipts.push(" ".into());
        assert_eq!(bundle.validate().unwrap_err().code, "empty_field");
        bundle.execution_receipts.clear();
        bundle.schema_version = 0;
        assert_eq!(bundle.validate().unwrap_err().code, "invalid_version");
    }

    #[test]
    fn manifest_checks_project_and_pin_of_every_dataset_and_artifact() {
        for field in ["datasetDigests", "artifactDigests"] {
            for (key, value, error) in [
                ("projectId", json!("other"), "cross_project_reference"),
                ("sha256", json!("corrupt"), "invalid_digest"),
                ("version", json!(0), "invalid_version"),
                ("artifactId", json!(" "), "empty_field"),
            ] {
                let mut wire = manifest();
                let mut second = artifact();
                second[key] = value;
                wire[field].as_array_mut().unwrap().push(second);
                let bundle: ReproductionManifest = from_value(wire).unwrap();
                assert_eq!(bundle.validate().unwrap_err().code, error, "{field}.{key}");
            }
        }
    }
}
