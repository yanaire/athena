//! Public provider settings shapes. The write-only key is absent from every reply.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthMode {
    None,
    ApiKey,
    EnvVar,
    #[serde(rename = "oauth_official_unavailable")]
    OAuthOfficialUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCredentialStatus {
    NotRequired,
    Missing,
    Configured,
    Expired,
    Revoked,
    Unavailable,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderProfileInput {
    pub id: Option<String>,
    pub revision: Option<i64>,
    pub adapter_id: String,
    pub display_name: String,
    pub endpoint: Option<String>,
    pub api_key_origin: Option<String>,
    pub auth_mode: ProviderAuthMode,
    pub api_key_env: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProfileView {
    pub id: String,
    pub revision: i64,
    pub adapter_id: String,
    pub display_name: String,
    pub endpoint: Option<String>,
    pub api_key_origin: Option<String>,
    pub auth_mode: ProviderAuthMode,
    pub api_key_env: Option<String>,
    pub default_model: Option<String>,
    pub reasoning_level: Option<String>,
    pub is_active: bool,
    pub updated_at: i64,
    pub has_credential: bool,
    pub credential_status: ProviderCredentialStatus,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCredentialView {
    pub revision: i64,
    pub has_credential: bool,
    pub credential_status: ProviderCredentialStatus,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAdapterView {
    pub adapter_id: &'static str,
    pub display_name: &'static str,
    pub endpoint_mode: &'static str,
    pub default_endpoint: Option<&'static str>,
    pub api_key: &'static str,
    pub api_key_env_default: Option<&'static str>,
    pub oauth_note: &'static str,
    pub supports_tools: bool,
    pub supports_reasoning_level: bool,
    pub supports_structured_output: bool,
    pub supports_image_input: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelView {
    pub id: String,
    pub supports_tools: bool,
    pub supports_reasoning_level: bool,
    pub supports_structured_output: bool,
    pub supports_image_input: bool,
    pub context_window: Option<u64>,
    pub reasoning_levels: Vec<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConnectionView {
    pub model_count: usize,
}
