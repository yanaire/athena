//! Version 1 of the native research execution and Follow AI wire contract.
use crate::{surface::VerificationState, EngineError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const RESEARCH_EVENT_SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ResearchEventKind {
    #[serde(rename = "research.planned")]
    ResearchPlanned,
    #[serde(rename = "tool.discovered")]
    ToolDiscovered,
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    #[serde(rename = "tool.started")]
    ToolStarted,
    #[serde(rename = "tool.completed")]
    ToolCompleted,
    #[serde(rename = "evidence.opened")]
    EvidenceOpened,
    #[serde(rename = "experiment.started")]
    ExperimentStarted,
    #[serde(rename = "artifact.published")]
    ArtifactPublished,
    #[serde(rename = "verification.completed")]
    VerificationCompleted,
    #[serde(rename = "research.paused")]
    ResearchPaused,
    #[serde(rename = "research.cancelled")]
    ResearchCancelled,
    #[serde(rename = "research.completed")]
    ResearchCompleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceTarget {
    PaperReader,
    Notebook,
    Browser,
    SignalViewer,
    CadViewer,
    PluginSurface,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactEditionRef {
    #[schemars(length(min = 1))]
    pub name: String,
    #[schemars(range(min = 1))]
    pub version: u64,
    #[schemars(regex(pattern = "^[0-9A-Fa-f]{64}$"))]
    pub sha256: String,
    #[schemars(length(min = 1))]
    pub media_type: String,
    pub surface: SurfaceTarget,
    pub verification_state: VerificationState,
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_research_event", message)
}

impl ArtifactEditionRef {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.name.trim().is_empty() || self.media_type.trim().is_empty() || self.version == 0 {
            return Err(invalid(
                "An edition requires a name, media type and positive version.",
            ));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid(
                "An edition requires a 64-character hexadecimal SHA-256 digest.",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceConnection {
    pub target: SurfaceTarget,
    #[schemars(length(min = 1))]
    pub project_id: String,
    #[schemars(length(min = 1))]
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_tab_id: Option<String>,
    #[schemars(length(min = 1))]
    pub follow_ai_action: String,
}

impl SurfaceConnection {
    pub fn for_artifact(project: &str, session: &str, artifact: &ArtifactEditionRef) -> Self {
        Self {
            target: artifact.surface,
            project_id: project.into(),
            session_id: session.into(),
            artifact_name: Some(artifact.name.clone()),
            artifact_version: Some(artifact.version),
            artifact_sha256: Some(artifact.sha256.clone()),
            plugin_id: None,
            browser_tab_id: None,
            follow_ai_action: "open_edition".into(),
        }
    }

    fn validate_for(&self, event: &ResearchEvent) -> Result<(), EngineError> {
        if self.project_id != event.project_id || self.session_id != event.session_id {
            return Err(invalid(
                "Follow AI must address the event's project and session.",
            ));
        }
        if self.follow_ai_action.trim().is_empty() {
            return Err(invalid("A surface connection requires a Follow AI action."));
        }
        if self
            .plugin_id
            .as_ref()
            .is_some_and(|id| self.target != SurfaceTarget::PluginSurface || id.trim().is_empty())
            || self
                .browser_tab_id
                .as_ref()
                .is_some_and(|id| self.target != SurfaceTarget::Browser || id.trim().is_empty())
        {
            return Err(invalid(
                "A live instance ID must identify its corresponding surface.",
            ));
        }

        if let Some(artifact) = &event.artifact {
            if self.target != artifact.surface
                || self.artifact_name.as_ref() != Some(&artifact.name)
                || self.artifact_version != Some(artifact.version)
                || !self
                    .artifact_sha256
                    .as_ref()
                    .is_some_and(|sha| sha.eq_ignore_ascii_case(&artifact.sha256))
            {
                return Err(invalid(
                    "Follow AI must pin the same surface, name, version and digest as the event.",
                ));
            }
        } else if self.artifact_name.is_some()
            || self.artifact_version.is_some()
            || self.artifact_sha256.is_some()
        {
            return Err(invalid(
                "Edition pins require the corresponding event artifact.",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResearchEvent {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u16,
    pub kind: ResearchEventKind,
    #[schemars(length(min = 1))]
    pub project_id: String,
    #[schemars(length(min = 1))]
    pub session_id: String,
    #[schemars(length(min = 1))]
    pub worker_id: String,
    #[schemars(length(min = 1))]
    pub execution_id: String,
    pub timestamp_unix_ms: u64,
    pub artifact: Option<ArtifactEditionRef>,
    pub follow_ai_target: Option<SurfaceConnection>,
    pub payload: Value,
}

impl ResearchEvent {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.schema_version != RESEARCH_EVENT_SCHEMA_VERSION {
            return Err(invalid("Unsupported research event schema version."));
        }
        if [
            &self.project_id,
            &self.session_id,
            &self.worker_id,
            &self.execution_id,
        ]
        .iter()
        .any(|id| id.trim().is_empty())
        {
            return Err(invalid(
                "Research events require project, session, worker and execution IDs.",
            ));
        }
        if let Some(artifact) = &self.artifact {
            artifact.validate()?;
        }
        if let Some(target) = &self.follow_ai_target {
            target.validate_for(self)?;
        }
        match self.kind {
            ResearchEventKind::ArtifactPublished
                if self.artifact.is_none() || self.follow_ai_target.is_none() =>
            {
                return Err(invalid(
                    "Publication events require an edition and its surface connection.",
                ));
            }
            ResearchEventKind::EvidenceOpened
                if !self.follow_ai_target.as_ref().is_some_and(|target| {
                    self.artifact.is_some()
                        || target.browser_tab_id.is_some()
                        || target.plugin_id.is_some()
                }) =>
            {
                return Err(invalid("Opened evidence requires a pinned edition or a live browser or plugin instance."));
            }
            _ => {}
        }
        if has_progress_claim(&self.payload) {
            return Err(invalid(
                "Research events cannot report estimated completion.",
            ));
        }
        Ok(())
    }
}

/// Return the transport schema without requiring consumers to depend on schemars.
pub fn research_event_schema() -> schemars::Schema {
    schemars::schema_for!(ResearchEvent)
}

fn has_progress_claim(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            let key: String = key
                .bytes()
                .filter(u8::is_ascii_alphanumeric)
                .map(|b| char::from(b.to_ascii_lowercase()))
                .collect();
            // Keep domain metrics such as accuracyPercent and progressionFreeSurvival.
            let unit = ["percent", "pct", "ratio", "fraction"]
                .iter()
                .any(|unit| key.contains(unit));
            let estimate_words = [
                "synthetic",
                "estimated",
                "fabricated",
                "interpolated",
                "simulated",
                "fake",
            ];
            let estimate = estimate_words.iter().any(|marker| key.contains(marker));
            let progress_field = key
                .split_once("progress")
                .is_some_and(|(_, tail)| !tail.starts_with("ion") && !tail.starts_with("iv"));
            progress_field
                || matches!(
                    key.as_str(),
                    "completion" | "percent" | "percentage" | "pct"
                )
                || ((unit || estimate)
                    && ["complet", "done", "finish"]
                        .iter()
                        .any(|marker| key.contains(marker)))
                || ["percent", "percentage", "pct"].iter().any(|unit| {
                    key.strip_prefix(unit)
                        .or_else(|| key.strip_suffix(unit))
                        .is_some_and(|word| estimate_words.contains(&word))
                })
                || has_progress_claim(value)
        }),
        Value::Array(items) => items.iter().any(has_progress_claim),
        Value::String(text) => {
            let text = text.to_ascii_lowercase().replace(" percent", "%");
            text.match_indices('%').any(|(index, _)| {
                let before = text[..index].trim_end();
                let after = text[index + 1..]
                    .trim_start()
                    .split(|c: char| !c.is_ascii_alphabetic())
                    .next();
                let label = before
                    .trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
                    .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '='));
                before.ends_with(|c: char| c.is_ascii_digit())
                    && (matches!(
                        after,
                        Some("complete" | "completed" | "done" | "finished" | "progress")
                    ) || ["progress", "progress is", "completion", "completion is"]
                        .iter()
                        .any(|suffix| label.ends_with(suffix)))
            })
        }
        _ => false,
    }
}

/// Select a viewer for a host-published name and MIME type. Routing grants no host permissions.
pub fn infer_surface_for_media_type(name: &str, media_type: &str) -> SurfaceTarget {
    let name = name.trim().to_ascii_lowercase();
    let media = media_type.trim().to_ascii_lowercase();
    let mime = media.split(';').next().unwrap_or("").trim();
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    let tagged = |tags: &[&str]| {
        name.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| tags.contains(&word))
    };
    if name.starts_with("ui://")
        || tagged(&["plugin"])
        || mime.contains("plugin")
        || media.contains("mcp-app")
    {
        SurfaceTarget::PluginSurface
    } else if ext == "ipynb" || mime.contains("ipynb") || mime.contains("jupyter") {
        SurfaceTarget::Notebook
    } else if matches!(ext, "step" | "stp" | "fcstd" | "stl")
        || matches!(
            mime,
            "model/step" | "model/stl" | "application/x-extension-fcstd"
        )
    {
        SurfaceTarget::CadViewer
    } else if matches!(ext, "pdf" | "jats" | "nxml")
        || mime == "application/pdf"
        || mime.contains("jats")
    {
        SurfaceTarget::PaperReader
    } else if matches!(ext, "csv" | "svg" | "emg")
        || matches!(mime, "text/csv" | "image/svg+xml")
        || mime.contains("emg")
        || mime.contains("signal")
    {
        SurfaceTarget::SignalViewer
    } else if tagged(&["literature", "jats", "pubmed", "crossref"]) || mime.contains("literature") {
        SurfaceTarget::PaperReader
    } else if tagged(&["signal", "emg", "rms"]) {
        SurfaceTarget::SignalViewer
    } else {
        SurfaceTarget::Browser
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn research_events_schema_describes_version_and_artifact_digest() {
        let schema = research_event_schema();
        assert_eq!(
            schema.as_value()["properties"]["schemaVersion"]["maximum"],
            1
        );
        assert_eq!(
            schema.as_value()["$defs"]["ArtifactEditionRef"]["properties"]["sha256"]["pattern"],
            "^[0-9A-Fa-f]{64}$"
        );
    }

    #[test]
    fn research_events_reject_display_progress_and_preserve_observed_metrics() {
        for payload in [
            serde_json::json!({"observations": [{"syntheticProgress": true}]}),
            serde_json::json!({"interpolated_percentage": 42}),
            serde_json::json!({"interpolatedProgressValue": 0.42}),
            serde_json::json!({"estimatedCompletion": 42}),
            serde_json::json!({"progressValue": 0.42}),
            serde_json::json!({"message": "Research is 42% complete."}),
            serde_json::json!({"message": "42 percent complete."}),
            serde_json::json!({"message": "Progress: 42%."}),
        ] {
            assert!(has_progress_claim(&payload));
        }
        assert!(!has_progress_claim(&serde_json::json!({
            "accuracyPercent": 92.5, "estimatedYieldPercent": 4.5,
            "progressionFreeSurvival": "42%", "diseaseProgressionPercent": 1.6, "completedTrials": 3
        })));
    }
}
