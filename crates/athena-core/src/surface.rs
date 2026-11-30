//! Transport-independent contracts for Athena Surfaces:
//! - Explicit reference types (Publication, ToolResult, ExternalAppInstance, LargeDatasetRef)
//! - Four-state verification taxonomy (Published, IntegrityVerified, IndependentlyVerified, Rejected)
//! - Action trust-boundary policy (LocalViewOnly vs HostExecution requiring Rust approval policy)
//! - Large scientific dataset reference validation beyond `athena-storage`'s 8 MiB inline BLOB limit.
use crate::EngineError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Mirrors `athena_storage::publication::MAX_PUBLICATION_BYTES` (8 MiB inline SQLite BLOB cap).
pub const INLINE_PUBLICATION_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Mirrors the exact 9 MIME types permitted by `athena_storage::publication::validate`.
pub const INLINE_PUBLICATION_MEDIA_TYPES: &[&str] = &[
    "application/json",
    "application/pdf",
    "text/csv",
    "text/plain",
    "text/markdown",
    "application/x-tex",
    "application/x-bibtex",
    "image/png",
    "image/svg+xml",
];

/// Verified media types permitted for external content-addressed `LargeDatasetReference` descriptors.
pub const LARGE_DATASET_MEDIA_TYPES: &[&str] = &[
    "application/vnd.apache.parquet",
    "application/x-hdf5",
    "application/vnd.apache.arrow.file",
    "application/vnd.apache.arrow.stream",
    "application/x-netcdf",
    "text/csv",
    "application/json",
    "image/tiff",
    "application/dicom",
    "model/gltf-binary",
    "model/step",
    "model/stl",
];

pub const MIN_CHUNK_BYTES: u64 = 64 * 1024;
pub const MAX_CHUNK_BYTES: u64 = 16 * 1024 * 1024;

/// Four mutually exclusive verification levels surfaced to researchers.
/// Integrity verification (SHA-256) MUST NOT be conflated with Independent Verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerificationState {
    Published,
    IntegrityVerified,
    IndependentlyVerified,
    Rejected,
}

/// Trust boundary classification for surface renderers and hosts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceTrustBoundary {
    /// First-party deterministic DOM/SVG renderer (no arbitrary JS execution).
    NativeRenderer,
    /// Third-party SEP-1865 sandboxed iframe host (`io.modelcontextprotocol/ui`).
    McpAppsHost,
}

/// Explicit reference discriminant separating durable publications, ephemeral tool receipts,
/// external MCP App instances, and large chunked scientific datasets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceReferenceKind {
    PublicationRef,
    ToolResultRef,
    ExternalAppInstance,
    LargeDatasetRef,
}

/// Immutable host-published edition pointer (bounded by `INLINE_PUBLICATION_MAX_BYTES`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicationReference {
    pub project_id: String,
    pub name: String,
    pub version: u64,
    pub media_type: String,
    pub sha256: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub verification_state: VerificationState,
}

/// Content-addressed reference for large or binary scientific datasets exceeding
/// `INLINE_PUBLICATION_MAX_BYTES` (8 MiB) or outside the 9 inline publication MIME types.
/// Raw bytes stay in external/chunked storage and are accessed via bounded host range reads;
/// an optional `preview_publication` holds a <= 8 MiB summary/downsampled edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LargeDatasetReference {
    pub schema_version: u16,
    pub dataset_id: String,
    pub project_id: String,
    pub name: String,
    pub version: u64,
    pub format: String,
    pub media_type: String,
    pub total_bytes: u64,
    pub sha256: String,
    pub chunk_count: u64,
    pub chunk_size_bytes: u64,
    pub access_policy: String,
    pub verification_state: VerificationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_publication: Option<PublicationReference>,
}

fn is_valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl PublicationReference {
    pub fn validate(&self) -> Result<(), EngineError> {
        let valid_name = !self.name.is_empty()
            && self.name.len() <= 180
            && !self.name.starts_with('.')
            && self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if !is_valid_id(&self.project_id)
            || !valid_name
            || self.version == 0
            || !INLINE_PUBLICATION_MEDIA_TYPES.contains(&self.media_type.as_str())
            || !is_valid_sha256(&self.sha256)
            || self.bytes > INLINE_PUBLICATION_MAX_BYTES as u64
        {
            return Err(EngineError::new(
                "invalid_publication_ref",
                "Expected a scoped inline publication reference within 8 MiB and allowed MIME types.",
            ));
        }
        Ok(())
    }
}

impl LargeDatasetReference {
    pub fn validate(&self) -> Result<(), EngineError> {
        let valid_name = !self.name.is_empty()
            && self.name.len() <= 180
            && !self.name.starts_with('.')
            && self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        let valid_format = matches!(
            self.format.as_str(),
            "parquet"
                | "hdf5"
                | "arrow"
                | "netcdf"
                | "csv-chunked"
                | "json-chunked"
                | "tiff-stack"
                | "dicom"
                | "gltf"
                | "step"
                | "stl"
        );
        let requires_external = self.total_bytes > INLINE_PUBLICATION_MAX_BYTES as u64
            || !INLINE_PUBLICATION_MEDIA_TYPES.contains(&self.media_type.as_str());
        if self.schema_version != 1
            || !is_valid_id(&self.dataset_id)
            || !is_valid_id(&self.project_id)
            || !valid_name
            || self.version == 0
            || !valid_format
            || !LARGE_DATASET_MEDIA_TYPES.contains(&self.media_type.as_str())
            || self.total_bytes == 0
            || !requires_external
            || !is_valid_sha256(&self.sha256)
            || self.chunk_count == 0
            || self.chunk_size_bytes < MIN_CHUNK_BYTES
            || self.chunk_size_bytes > MAX_CHUNK_BYTES
            || self.access_policy != "host_stream_range_only"
        {
            return Err(EngineError::new(
                "invalid_large_dataset_ref",
                "LargeDatasetReference requires schema v1, valid SHA-256, chunk bounds, host_stream_range_only policy, and size > 8 MiB or external scientific MIME type.",
            ));
        }
        if let Some(preview) = &self.preview_publication {
            preview.validate()?;
            if preview.project_id != self.project_id {
                return Err(EngineError::new(
                    "cross_project_preview_ref",
                    "Preview publication must belong to the same project as the dataset.",
                ));
            }
        }
        Ok(())
    }
}

/// Distinguishes local GUI-only surface interactions from backend execution actions
/// that must pass Rust permission and approval policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceActionKind {
    // Local GUI interactions: zero backend side-effects, never prompt for approval.
    SelectDataRange,
    SelectDataRow,
    ToggleSeries,
    SortTable,
    ZoomPanView,
    SwitchWorkspaceTab,
    // Backend execution actions: MUST pass Rust permission and approval policy.
    InvokeMcpTool,
    SubmitBotSelectionTask,
    RerunAnalysis,
    OpenExternalLink,
    ExportPublishedFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceActionPolicyDecision {
    pub requires_host_policy: bool,
    pub requires_explicit_approval_check: bool,
    pub mutates_existing_publication: bool,
}

/// Evaluates whether a surface action is a pure local GUI manipulation or must
/// pass through Rust permission/approval policy. Re-runs NEVER mutate prior editions.
pub const fn evaluate_surface_action(action: SurfaceActionKind) -> SurfaceActionPolicyDecision {
    match action {
        SurfaceActionKind::SelectDataRange
        | SurfaceActionKind::SelectDataRow
        | SurfaceActionKind::ToggleSeries
        | SurfaceActionKind::SortTable
        | SurfaceActionKind::ZoomPanView
        | SurfaceActionKind::SwitchWorkspaceTab => SurfaceActionPolicyDecision {
            requires_host_policy: false,
            requires_explicit_approval_check: false,
            mutates_existing_publication: false,
        },
        SurfaceActionKind::InvokeMcpTool
        | SurfaceActionKind::SubmitBotSelectionTask
        | SurfaceActionKind::RerunAnalysis
        | SurfaceActionKind::OpenExternalLink
        | SurfaceActionKind::ExportPublishedFile => SurfaceActionPolicyDecision {
            requires_host_policy: true,
            requires_explicit_approval_check: true,
            mutates_existing_publication: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sha() -> String {
        "8ef6391e7c272131f4a4be2ed8f3c09618bd593451d4ce89c73a25bf57fd74d6".to_string()
    }

    #[test]
    fn validates_large_dataset_reference_beyond_inline_8mib_cap() {
        let preview = PublicationReference {
            project_id: "proj-emg".into(),
            name: "emg-summary.json".into(),
            version: 1,
            media_type: "application/json".into(),
            sha256: sample_sha(),
            bytes: 4096,
            session_id: Some("sess-1".into()),
            run_id: Some("run-1".into()),
            verification_state: VerificationState::IntegrityVerified,
        };
        let dataset = LargeDatasetReference {
            schema_version: 1,
            dataset_id: "ds-emg-001".into(),
            project_id: "proj-emg".into(),
            name: "emg-recording-ch16.parquet".into(),
            version: 1,
            format: "parquet".into(),
            media_type: "application/vnd.apache.parquet".into(),
            total_bytes: 128 * 1024 * 1024,
            sha256: sample_sha(),
            chunk_count: 64,
            chunk_size_bytes: 2 * 1024 * 1024,
            access_policy: "host_stream_range_only".into(),
            verification_state: VerificationState::IntegrityVerified,
            preview_publication: Some(preview),
        };
        assert!(dataset.validate().is_ok());
    }

    #[test]
    fn rejects_inline_sized_json_masquerading_as_large_dataset_and_cross_project_preview() {
        let too_small = LargeDatasetReference {
            schema_version: 1,
            dataset_id: "ds-small".into(),
            project_id: "proj-a".into(),
            name: "small.json".into(),
            version: 1,
            format: "json-chunked".into(),
            media_type: "application/json".into(),
            total_bytes: 1024,
            sha256: sample_sha(),
            chunk_count: 1,
            chunk_size_bytes: MIN_CHUNK_BYTES,
            access_policy: "host_stream_range_only".into(),
            verification_state: VerificationState::Published,
            preview_publication: None,
        };
        assert_eq!(too_small.validate().unwrap_err().code, "invalid_large_dataset_ref");

        let cross_project = LargeDatasetReference {
            schema_version: 1,
            dataset_id: "ds-hdf5".into(),
            project_id: "proj-a".into(),
            name: "scan.h5".into(),
            version: 1,
            format: "hdf5".into(),
            media_type: "application/x-hdf5".into(),
            total_bytes: 64 * 1024 * 1024,
            sha256: sample_sha(),
            chunk_count: 16,
            chunk_size_bytes: 4 * 1024 * 1024,
            access_policy: "host_stream_range_only".into(),
            verification_state: VerificationState::Published,
            preview_publication: Some(PublicationReference {
                project_id: "proj-b".into(),
                name: "summary.json".into(),
                version: 1,
                media_type: "application/json".into(),
                sha256: sample_sha(),
                bytes: 512,
                session_id: None,
                run_id: None,
                verification_state: VerificationState::Published,
            }),
        };
        assert_eq!(
            cross_project.validate().unwrap_err().code,
            "cross_project_preview_ref"
        );
    }

    #[test]
    fn separates_local_gui_actions_from_host_policy_execution() {
        let local = evaluate_surface_action(SurfaceActionKind::SelectDataRange);
        assert!(!local.requires_host_policy);
        assert!(!local.requires_explicit_approval_check);
        assert!(!local.mutates_existing_publication);

        let exec = evaluate_surface_action(SurfaceActionKind::RerunAnalysis);
        assert!(exec.requires_host_policy);
        assert!(exec.requires_explicit_approval_check);
        assert!(!exec.mutates_existing_publication);
    }
}
