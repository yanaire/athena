//! Types serialized by the local desktop bridge and consumed by the renderer.
use crate::{pi_archive::PiArchivePage, Event};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub mod providers;

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub model: Option<String>,
    pub model_tools: bool,
    pub reasoning_level: Option<String>,
    /// Server-side routing state read in the same snapshot as the project model.
    #[serde(skip)]
    pub model_binding: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectTemplate {
    Research,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearancePreferences {
    pub theme: AppearanceTheme,
    pub text_size: AppearanceTextSize,
    pub reduced_motion: bool,
    pub default_side_view: AppearanceSideView,
    pub send_key: AppearanceSendKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 32))]
    pub dismissed_migration_fingerprints: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceTheme {
    Light,
    Dark,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceTextSize {
    Compact,
    Default,
    Large,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceSideView {
    Home,
    Browser,
    Files,
    Workflow,
    Artifacts,
    Timeline,
    Knowledge,
    Research,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceSendKey {
    Enter,
    ModEnter,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub id: String,
    pub project_id: String,
    pub name: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct NativeCapabilities {
    #[serde(rename = "workspaceShell")]
    pub workspace_shell: bool,
    #[serde(rename = "appearancePreferences")]
    pub appearance_preferences: bool,
    #[serde(rename = "pluginExecution")]
    pub plugin_execution: bool,
    #[serde(rename = "scopedRouting")]
    pub scoped_routing: bool,
    #[serde(rename = "engineeringRuns")]
    pub engineering_runs: bool,
    #[serde(rename = "attachmentImport")]
    pub attachment_import: bool,
    #[serde(rename = "autonomousStudy")]
    pub autonomous_study: bool,
    #[serde(rename = "emgAnalysis")]
    pub emg_analysis: bool,
    #[serde(rename = "numericMission")]
    pub numeric_mission: bool,
    #[serde(rename = "paperWriting")]
    pub paper_writing: bool,
    #[serde(rename = "paperExport")]
    pub paper_export: bool,
    #[serde(rename = "pdfPreview")]
    pub pdf_preview: bool,
    #[serde(rename = "figurePreview")]
    pub figure_preview: bool,
    #[serde(rename = "publicPdfAcquisition")]
    pub public_pdf_acquisition: bool,
    pub code_mode: bool,
    #[serde(rename = "researchKnowledge")]
    pub research_knowledge: bool,
    pub projects: bool,
    pub sessions: bool,
    #[serde(rename = "modelSelection")]
    pub model_selection: bool,
    #[serde(rename = "nativeProviderSettings")]
    pub native_provider_settings: bool,
    pub streaming: bool,
    pub replay: bool,
    pub cancellation: bool,
    #[serde(rename = "chatMcp")]
    pub chat_mcp: bool,
    #[serde(rename = "descriptiveStats")]
    pub descriptive_stats: bool,
    #[serde(rename = "scheduledReminders")]
    pub scheduled_reminders: bool,
    #[serde(rename = "reminderManagement")]
    pub reminder_management: bool,
    #[serde(rename = "measurementScheduling")]
    pub measurement_scheduling: bool,
    pub bot_registry: bool,
    pub bot_direct: bool,
    pub team_mode: bool,
    pub optimize: bool,
    pub extensions: bool,
    pub mention_routing: bool,
    #[serde(rename = "paperDiscovery")]
    pub paper_discovery: bool,
    #[serde(rename = "literatureEvidence")]
    pub literature_evidence: bool,
    #[serde(rename = "researchBoard")]
    pub research_board: bool,
    #[serde(rename = "citationVerification")]
    pub citation_verification: bool,
    pub publications: bool,
    pub system_web_links: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Native,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub provider_id: String,
    pub active_provider_profile_id: Option<String>,
    pub engine_kind: EngineKind,
    pub managed_storage_path: String,
    pub capabilities: NativeCapabilities,
    #[serde(flatten)]
    pub selection: Selection,
}

#[derive(Serialize, Clone, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveEvent<'a> {
    pub project_id: &'a str,
    pub event: &'a Event,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub run_id: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplayPage {
    pub events: Vec<Event>,
    pub high_water: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<PiArchivePage>,
}

/// Any of the typed wire payloads sent at bootstrap, admission, streaming or replay.
#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub enum DesktopPayload<'a> {
    Bootstrap(Snapshot),
    Live(LiveEvent<'a>),
    Started(Started),
    Replay(ReplayPage),
    ProviderProfile(providers::ProviderProfileView),
    ProviderProfiles(Vec<providers::ProviderProfileView>),
    ProviderCatalog(Vec<providers::ProviderAdapterView>),
    ProviderModels(Vec<providers::ProviderModelView>),
    ProviderCredential(providers::ProviderCredentialView),
    ProviderConnection(providers::ProviderConnectionView),
}

/// Generate the serialization contract, including nullable fields always written by the host.
pub fn schema() -> schemars::Schema {
    let mut generator = schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator();
    generator.subschema_for::<providers::ProviderProfileInput>();
    generator.subschema_for::<AppearancePreferences>();
    generator.subschema_for::<ProjectTemplate>();
    generator.into_root_schema_for::<DesktopPayload>()
}

#[cfg(test)]
mod tests {
    #[test]
    fn published_desktop_schema_matches_the_wire() {
        let published: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/native-engine/desktop-v1.schema.json"
        ))
        .unwrap();
        assert_eq!(serde_json::to_value(super::schema()).unwrap(), published);
    }
}
