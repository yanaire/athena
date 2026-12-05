//! Transport-independent contracts for Athena Surfaces:
//! - Explicit reference types (Publication, ToolResult, ExternalAppInstance, LargeDatasetRef)
//! - Four-state verification taxonomy (Published, IntegrityVerified, IndependentlyVerified, Rejected)
//! - Structured `SurfaceSelectionContext` for provenance-pinned Bot / Engineering re-execution
//! - Action trust-boundary policy (LocalViewOnly vs HostExecution requiring Rust approval policy)
//! - Large scientific dataset reference validation beyond `athena-storage`'s 8 MiB inline BLOB limit.
use crate::engineering::SurfaceKind;
use crate::EngineError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Mirrors `athena_storage::publication::MAX_PUBLICATION_BYTES` (8 MiB inline SQLite BLOB cap).
pub const INLINE_PUBLICATION_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Mirrors the exact 17 MIME types permitted by `athena_storage::publication::validate`.
pub const INLINE_PUBLICATION_MEDIA_TYPES: &[&str] = &[
    "application/json",
    "application/x-extension-fcstd",
    "model/step",
    "model/stl",
    "application/x-gmsh",
    "application/vnd.vtk",
    "application/x-nifti",
    "application/x-kicad-pcb",
    "application/x-kicad-schematic",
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
    "application/x-nifti",
    "application/vnd.vtk",
    "application/x-gmsh",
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

/// v0.4.0 artifact references use the same four verification levels.
pub type VerificationLevel = VerificationState;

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
    pub surface_kind: Option<SurfaceKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub verification_state: VerificationState,
}

/// Structured, provenance-pinned user selection dispatched from an interactive Surface
/// to a Research Bot or Engineering SDK execution request (never overwriting prior editions).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceSelectionContext {
    pub project_id: String,
    pub artifact_name: String,
    pub artifact_version: u64,
    pub artifact_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_kind: Option<SurfaceKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_rows: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_range_seconds: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub experiment_conditions: BTreeMap<String, String>,
}

impl SurfaceSelectionContext {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.project_id.trim().is_empty()
            || self.artifact_name.trim().is_empty()
            || self.artifact_version == 0
            || !is_valid_sha256(&self.artifact_sha256)
        {
            return Err(EngineError::new(
                "invalid_surface_selection",
                "Surface selection must pin an exact project publication name, version, and SHA-256.",
            ));
        }
        if let Some([start, end]) = self.time_range_seconds {
            if !start.is_finite() || !end.is_finite() || start > end {
                return Err(EngineError::new(
                    "invalid_surface_selection",
                    "Selected time window must contain finite ordered bounds.",
                ));
            }
        }
        if self.selected_columns.len() > 64
            || self.selected_channels.len() > 64
            || self.selected_rows.len() > 1024
            || self.experiment_conditions.len() > 32
        {
            return Err(EngineError::new(
                "invalid_surface_selection",
                "Surface selection exceeds bounded field limits.",
            ));
        }
        Ok(())
    }
}

/// Content-addressed reference for large or binary scientific datasets exceeding
/// `INLINE_PUBLICATION_MAX_BYTES` (8 MiB) or outside the inline publication MIME types.
/// Raw bytes stay in external/chunked storage and are accessed via bounded host range reads;
/// an optional `preview_publication` holds a <= 8 MiB summary/downsampled edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LargeDatasetReference {
    pub dataset_id: String,
    pub project_id: String,
    pub name: String,
    pub media_type: String,
    pub sha256: String,
    pub total_bytes: u64,
    pub chunk_bytes: u64,
    pub access_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_publication: Option<PublicationReference>,
    pub verification_state: VerificationState,
}

impl LargeDatasetReference {
    /// Validates that a large dataset descriptor truly requires external storage,
    /// obeys bounded chunk sizing, carries a valid SHA-256 digest, and never
    /// cross-references a preview publication from another project.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.dataset_id.trim().is_empty()
            || self.project_id.trim().is_empty()
            || self.name.trim().is_empty()
        {
            return Err(EngineError::new(
                "invalid_large_dataset",
                "LargeDatasetReference requires non-empty dataset_id, project_id, and name.",
            ));
        }
        if !is_valid_sha256(&self.sha256) {
            return Err(EngineError::new(
                "invalid_large_dataset",
                "LargeDatasetReference requires a 64-character lowercase hex SHA-256 digest.",
            ));
        }
        if !LARGE_DATASET_MEDIA_TYPES.contains(&self.media_type.as_str()) {
            return Err(EngineError::new(
                "unsupported_large_dataset_media_type",
                "Media type is not permitted for LargeDatasetReference.",
            ));
        }
        let inline_allowed = INLINE_PUBLICATION_MEDIA_TYPES.contains(&self.media_type.as_str());
        if self.total_bytes <= INLINE_PUBLICATION_MAX_BYTES as u64 && inline_allowed {
            return Err(EngineError::new(
                "inline_publication_required",
                "Datasets <= 8 MiB with an inline MIME type must be stored as a standard Publication.",
            ));
        }
        if self.chunk_bytes < MIN_CHUNK_BYTES || self.chunk_bytes > MAX_CHUNK_BYTES {
            return Err(EngineError::new(
                "invalid_chunk_size",
                "Chunk size must be between 64 KiB and 16 MiB.",
            ));
        }
        if self.access_mode != "host_stream_range_only" {
            return Err(EngineError::new(
                "invalid_access_mode",
                "LargeDatasetReference must enforce host_stream_range_only access.",
            ));
        }
        if let Some(preview) = &self.preview_publication {
            if preview.project_id != self.project_id {
                return Err(EngineError::new(
                    "cross_project_preview",
                    "Preview publication must belong to the same project as the large dataset.",
                ));
            }
            if preview.bytes > INLINE_PUBLICATION_MAX_BYTES as u64
                || !INLINE_PUBLICATION_MEDIA_TYPES.contains(&preview.media_type.as_str())
                || !is_valid_sha256(&preview.sha256)
            {
                return Err(EngineError::new(
                    "invalid_preview_publication",
                    "Preview publication must satisfy inline 8 MiB, MIME, and SHA-256 limits.",
                ));
            }
        }
        Ok(())
    }
}

/// Classification of user interactions on a Surface for permission & approval routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceActionKind {
    LocalZoom,
    LocalPan,
    LocalSort,
    LocalFilter,
    LocalSelectRange,
    LocalSwitchTab,
    LocalToggleCompare,
    SubmitBotSelectionTask,
    RerunAnalysis,
    EngineeringSubmit,
    McpAppToolCall,
    LargeDatasetRangeRead,
    ExportExternal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceActionPolicy {
    pub requires_host_execution: bool,
    pub requires_host_policy: bool,
    pub may_prompt_approval: bool,
}

/// Strictly separates pure local GUI interactions (never prompting for approval)
/// from host/backend executions (always passing through Rust/host permission & approval policy).
pub const fn evaluate_surface_action(kind: SurfaceActionKind) -> SurfaceActionPolicy {
    match kind {
        SurfaceActionKind::LocalZoom
        | SurfaceActionKind::LocalPan
        | SurfaceActionKind::LocalSort
        | SurfaceActionKind::LocalFilter
        | SurfaceActionKind::LocalSelectRange
        | SurfaceActionKind::LocalSwitchTab
        | SurfaceActionKind::LocalToggleCompare => SurfaceActionPolicy {
            requires_host_execution: false,
            requires_host_policy: false,
            may_prompt_approval: false,
        },
        SurfaceActionKind::SubmitBotSelectionTask
        | SurfaceActionKind::RerunAnalysis
        | SurfaceActionKind::EngineeringSubmit
        | SurfaceActionKind::McpAppToolCall
        | SurfaceActionKind::LargeDatasetRangeRead
        | SurfaceActionKind::ExportExternal => SurfaceActionPolicy {
            requires_host_execution: true,
            requires_host_policy: true,
            may_prompt_approval: true,
        },
    }
}

pub(crate) fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    #[test]
    fn validates_large_dataset_reference_beyond_inline_8mib_cap() {
        let preview = PublicationReference {
            project_id: "proj-1".into(),
            name: "emg-summary.json".into(),
            version: 1,
            media_type: "application/json".into(),
            sha256: sha('a'),
            bytes: 4096,
            surface_kind: Some(SurfaceKind::ScientificSignal),
            session_id: Some("sess-1".into()),
            run_id: Some("run-1".into()),
            verification_state: VerificationState::IntegrityVerified,
        };
        let dataset = LargeDatasetReference {
            dataset_id: "ds-emg-01".into(),
            project_id: "proj-1".into(),
            name: "recording-100khz.parquet".into(),
            media_type: "application/vnd.apache.parquet".into(),
            sha256: sha('b'),
            total_bytes: 128 * 1024 * 1024,
            chunk_bytes: 1024 * 1024,
            access_mode: "host_stream_range_only".into(),
            preview_publication: Some(preview),
            verification_state: VerificationState::IntegrityVerified,
        };
        assert!(dataset.validate().is_ok());
    }

    #[test]
    fn rejects_inline_sized_json_masquerading_as_large_dataset_and_cross_project_preview() {
        let too_small = LargeDatasetReference {
            dataset_id: "ds-small".into(),
            project_id: "proj-1".into(),
            name: "tiny.json".into(),
            media_type: "application/json".into(),
            sha256: sha('c'),
            total_bytes: 1024,
            chunk_bytes: 64 * 1024,
            access_mode: "host_stream_range_only".into(),
            preview_publication: None,
            verification_state: VerificationState::Published,
        };
        assert_eq!(
            too_small.validate().unwrap_err().code,
            "inline_publication_required"
        );

        let cross_project = LargeDatasetReference {
            dataset_id: "ds-big".into(),
            project_id: "proj-1".into(),
            name: "mesh.vtu".into(),
            media_type: "application/vnd.vtk".into(),
            sha256: sha('d'),
            total_bytes: 32 * 1024 * 1024,
            chunk_bytes: 512 * 1024,
            access_mode: "host_stream_range_only".into(),
            preview_publication: Some(PublicationReference {
                project_id: "proj-other".into(),
                name: "preview.json".into(),
                version: 1,
                media_type: "application/json".into(),
                sha256: sha('e'),
                bytes: 512,
                surface_kind: Some(SurfaceKind::Mesh),
                session_id: None,
                run_id: None,
                verification_state: VerificationState::IntegrityVerified,
            }),
            verification_state: VerificationState::IntegrityVerified,
        };
        assert_eq!(
            cross_project.validate().unwrap_err().code,
            "cross_project_preview"
        );
    }

    #[test]
    fn validates_structured_surface_selection_context() {
        let mut conditions = BTreeMap::new();
        conditions.insert("resistance_ohms".into(), "2000".into());
        let valid = SurfaceSelectionContext {
            project_id: "proj-1".into(),
            artifact_name: "rc-low-pass-bode.csv".into(),
            artifact_version: 1,
            artifact_sha256: sha('f'),
            surface_kind: Some(SurfaceKind::Circuit),
            selected_columns: vec!["magnitude_db".into()],
            selected_channels: vec!["v_out".into()],
            selected_rows: vec![0, 1, 2],
            time_range_seconds: Some([0.0, 0.005]),
            experiment_conditions: conditions,
        };
        assert!(valid.validate().is_ok());

        let invalid_range = SurfaceSelectionContext {
            time_range_seconds: Some([0.005, 0.001]),
            ..valid
        };
        assert_eq!(
            invalid_range.validate().unwrap_err().code,
            "invalid_surface_selection"
        );
    }

    #[test]
    fn separates_local_gui_actions_from_host_policy_execution() {
        let local = evaluate_surface_action(SurfaceActionKind::LocalZoom);
        assert!(!local.requires_host_execution);
        assert!(!local.may_prompt_approval);

        let host = evaluate_surface_action(SurfaceActionKind::EngineeringSubmit);
        assert!(host.requires_host_execution);
        assert!(host.requires_host_policy);
        assert!(host.may_prompt_approval);
    }
}
