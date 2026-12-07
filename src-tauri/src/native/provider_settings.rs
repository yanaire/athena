use super::{
    chatgpt_oauth::{ChatGptCodexProvider, PROVIDER_ID},
    host, unavailable, BoundModel, NativeHost, Result,
};
use athena_core::desktop::{providers::*, Snapshot};
use athena_core::EngineError;
use athena_providers::{ConfiguredProvider, ProviderCapabilities, ProviderKind, ReasoningEffort};
use athena_storage::{
    providers::{ProviderProfile, ProviderProfileDraft},
    Selection,
};
use serde::{de::DeserializeOwned, Deserialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    sync::{Arc, MutexGuard},
};
use tauri::{
    ipc::{InvokeBody, Request},
    AppHandle,
};
use url::Url;

// Study admission only needs local metadata, even when the server has stalled.
pub(super) const STUDY_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfilePin {
    profile_id: String,
    revision: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OptionalProfilePin {
    profile_id: Option<String>,
    revision: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveProfileArgs {
    profile: ProviderProfileInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetKeyArgs {
    profile_id: String,
    revision: i64,
    api_key: String,
    expires_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SelectModelArgs {
    profile_id: String,
    revision: i64,
    project_id: String,
    model: String,
    reasoning_level: Option<String>,
}

// Tauri's automatic argument errors contain the rejected values.
fn provider_args<T: DeserializeOwned>(body: &InvokeBody) -> Result<T> {
    if let InvokeBody::Json(value) = body {
        if let Ok(args) = T::deserialize(value) {
            return Ok(args);
        }
    }
    Err(EngineError::new(
        "invalid_provider_input",
        "Invalid provider settings request.",
    ))
}

const ADAPTERS: &[(ProviderKind, &str, Option<&str>)] = &[
    (ProviderKind::Ollama, "Ollama", None),
    (
        ProviderKind::OpenAiResponses,
        "OpenAI Responses",
        Some("OPENAI_API_KEY"),
    ),
    (
        ProviderKind::OpenAiChatCompletions,
        "OpenAI Chat Completions",
        Some("OPENAI_API_KEY"),
    ),
    (
        ProviderKind::Anthropic,
        "Anthropic",
        Some("ANTHROPIC_API_KEY"),
    ),
    (
        ProviderKind::Gemini,
        "Gemini Developer API",
        Some("GEMINI_API_KEY"),
    ),
    (
        ProviderKind::OpenRouter,
        "OpenRouter",
        Some("OPENROUTER_API_KEY"),
    ),
    (ProviderKind::DeepSeek, "DeepSeek", Some("DEEPSEEK_API_KEY")),
    (ProviderKind::Azure, "Azure OpenAI", None),
    (ProviderKind::Xai, "xAI", Some("XAI_API_KEY")),
    (ProviderKind::Mistral, "Mistral", Some("MISTRAL_API_KEY")),
    (ProviderKind::Groq, "Groq", Some("GROQ_API_KEY")),
    (ProviderKind::LmStudio, "LM Studio", None),
    (ProviderKind::LlamaCpp, "llama.cpp", None),
    (ProviderKind::MlxLm, "MLX LM", None),
    (ProviderKind::OpenAiCompatible, "OpenAI-compatible", None),
];

fn fixed_key_env(kind: ProviderKind) -> Option<&'static str> {
    ADAPTERS
        .iter()
        .find(|(adapter, _, _)| *adapter == kind)
        .and_then(|(_, _, variable)| *variable)
}

fn endpoint_mode(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Azure => "azure",
        ProviderKind::OpenAiCompatible => "custom",
        ProviderKind::Ollama
        | ProviderKind::LmStudio
        | ProviderKind::LlamaCpp
        | ProviderKind::MlxLm => "loopback",
        _ => "fixed",
    }
}

fn oauth_note(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::OpenAiResponses | ProviderKind::OpenAiChatCompletions =>
            "Use an OpenAI Platform API key. Native ChatGPT or Codex account sign-in is unavailable.",
        ProviderKind::Anthropic =>
            "Use an Anthropic Console API key. Native Claude subscription sign-in is unavailable.",
        ProviderKind::Gemini =>
            "Use a Gemini Developer API key. Native Google account sign-in is unavailable.",
        ProviderKind::Azure =>
            "Use the API key for this Azure resource. Native Microsoft Entra sign-in is unavailable.",
        ProviderKind::OpenAiCompatible =>
            "Use an approved endpoint and its API key if required. Native account sign-in is unavailable.",
        kind if endpoint_mode(kind) == "loopback" =>
            "Connect to a local server with no account or API key.",
        _ => "Use an API key from this provider. Native account sign-in is unavailable.",
    }
}

fn catalog() -> Vec<ProviderAdapterView> {
    ADAPTERS
        .iter()
        .map(|&(kind, display_name, _)| ProviderAdapterView {
            adapter_id: kind.id(),
            display_name,
            endpoint_mode: endpoint_mode(kind),
            default_endpoint: kind.default_endpoint(),
            api_key: match endpoint_mode(kind) {
                "loopback" => "none",
                "custom" => "optional",
                _ => "required",
            },
            api_key_env_default: fixed_key_env(kind),
            oauth_note: oauth_note(kind),
            supports_tools: true,
            supports_reasoning_level: matches!(
                kind,
                ProviderKind::Ollama
                    | ProviderKind::OpenAiResponses
                    | ProviderKind::OpenAiChatCompletions
                    | ProviderKind::Anthropic
                    | ProviderKind::Gemini
                    | ProviderKind::DeepSeek
                    | ProviderKind::OpenRouter
                    | ProviderKind::Mistral
                    | ProviderKind::Groq
                    | ProviderKind::Xai
                    | ProviderKind::LlamaCpp
            ),
            supports_structured_output: false,
            supports_image_input: false,
        })
        .collect()
}

fn revision_changed() -> EngineError {
    EngineError::new(
        "provider_profile_changed",
        "The provider settings changed. Refresh and try again.",
    )
}

fn invalid_credentials(message: &'static str) -> EngineError {
    EngineError::new("invalid_credentials", message)
}

fn normalized_address(value: &str, origin: bool) -> Result<String> {
    let invalid = || {
        EngineError::new(
            if origin {
                "invalid_credentials"
            } else {
                "invalid_endpoint"
            },
            if origin {
                "Enter an approved HTTPS origin, including its port if applicable."
            } else {
                "Enter an HTTP(S) API base without credentials, a query, or a fragment."
            },
        )
    };
    if value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(invalid());
    }
    let url = Url::parse(value).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    if origin {
        if url.scheme() != "https" || url.path() != "/" {
            return Err(invalid());
        }
        Ok(url.origin().ascii_serialization())
    } else {
        Ok(url.to_string())
    }
}

fn adapter_origin(kind: ProviderKind, origin: Option<&str>) -> Option<&str> {
    matches!(kind, ProviderKind::Azure | ProviderKind::OpenAiCompatible)
        .then_some(origin)
        .flatten()
}

// A renderer may name a fixed provider's own API variable. Custom destinations
// may only use an environment binding explicitly approved by the launcher.
fn env_key_allowed(
    kind: ProviderKind,
    endpoint: Option<&str>,
    origin: Option<&str>,
    name: &str,
) -> bool {
    if fixed_key_env(kind) == Some(name) {
        return true;
    }
    let designated = env::var("ATHENA_NATIVE_API_KEY_ENV").ok();
    let launcher_kind = env::var("ATHENA_NATIVE_PROVIDER")
        .ok()
        .and_then(|value| value.parse::<ProviderKind>().ok());
    if designated.as_deref() != Some(name) || launcher_kind != Some(kind) {
        return false;
    }
    if endpoint_mode(kind) == "fixed" {
        return true;
    }
    let launcher_endpoint = env::var("ATHENA_NATIVE_PROVIDER_ENDPOINT")
        .ok()
        .and_then(|value| normalized_address(&value, false).ok());
    let launcher_origin = env::var("ATHENA_NATIVE_API_KEY_ORIGIN")
        .ok()
        .and_then(|value| normalized_address(&value, true).ok());
    launcher_endpoint.as_deref() == endpoint && launcher_origin.as_deref() == origin
}

fn read_profile_env(profile: &ProviderProfile) -> Result<String> {
    let kind = profile.adapter_id.parse()?;
    let name = profile
        .api_key_env
        .as_deref()
        .filter(|name| {
            env_key_allowed(
                kind,
                profile.endpoint.as_deref(),
                profile.api_key_origin.as_deref(),
                name,
            )
        })
        .ok_or_else(|| {
            invalid_credentials("The launcher has not approved this key variable for the provider.")
        })?;
    env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            invalid_credentials("The provider key variable is unavailable in Athena's environment.")
        })
}

fn profile_binding(profile: &ProviderProfile) -> String {
    let parts = (
        &profile.id,
        &profile.adapter_id,
        &profile.endpoint,
        &profile.api_key_origin,
        profile.auth_mode,
        &profile.api_key_env,
    );
    // The profile revision tracks edits and credential rotation independently
    // from the destination namespace used by existing project pins.
    let bytes = serde_json::to_vec(&parts).expect("provider binding contains only strings");
    format!("profile:{:x}", Sha256::digest(bytes))
}

#[derive(Clone)]
pub(super) struct ProviderRoute {
    pub(super) provider: ConfiguredProvider,
    profile: Option<ProviderProfile>,
    binding: String,
}

// Study fallback is scoped to this run. It must not replace the desktop chat profile.
pub(super) enum StudyRoute {
    Ollama(ProviderRoute),
    ChatGptOAuth {
        provider: Arc<ChatGptCodexProvider>,
        default_model: String,
    },
}

impl StudyRoute {
    pub(super) async fn model_capabilities(&self, model: &str) -> Result<ProviderCapabilities> {
        match self {
            Self::Ollama(route) => route.model_capabilities(model).await,
            Self::ChatGptOAuth { provider, .. } => provider.negotiated_capabilities(model),
        }
    }

    pub(super) fn binding(&self) -> &str {
        match self {
            Self::Ollama(route) => route.binding(),
            Self::ChatGptOAuth { .. } => PROVIDER_ID,
        }
    }

    pub(super) fn adapter(&self) -> &dyn athena_core::Provider {
        match self {
            Self::Ollama(route) => route.provider().adapter(),
            Self::ChatGptOAuth { provider, .. } => provider.as_ref(),
        }
    }
}

impl ProviderRoute {
    pub(super) fn chatgpt_oauth(model: &str) -> StudyRoute {
        StudyRoute::ChatGptOAuth {
            provider: Arc::new(ChatGptCodexProvider::default()),
            default_model: model.to_owned(),
        }
    }

    pub(super) fn is_ollama(&self) -> bool {
        matches!(self.provider, ConfiguredProvider::Ollama(_))
    }

    pub(super) fn provider(&self) -> &ConfiguredProvider {
        &self.provider
    }

    pub(super) fn binding(&self) -> &str {
        &self.binding
    }

    pub(super) fn profile_id(&self) -> Option<&str> {
        self.profile.as_ref().map(|profile| profile.id.as_str())
    }

    pub(super) fn default_model(&self) -> Option<&str> {
        self.profile.as_ref()?.default_model.as_deref()
    }

    pub(super) fn default_reasoning_level(&self) -> Option<&str> {
        self.profile.as_ref()?.reasoning_level.as_deref()
    }

    pub(super) fn legacy_unbound_model(&self) -> bool {
        self.profile.is_none() && self.is_ollama()
    }

    pub(super) async fn models(&self) -> Result<Vec<String>> {
        let mut models = self.provider.models().await?;
        models.sort_unstable();
        models.dedup();
        Ok(models)
    }

    pub(super) async fn model_capabilities(&self, model: &str) -> Result<ProviderCapabilities> {
        self.catalog_capabilities(model, &self.models().await?)
            .await
    }

    async fn catalog_capabilities(
        &self,
        model: &str,
        catalog: &[String],
    ) -> Result<ProviderCapabilities> {
        if !catalog.iter().any(|tag| tag == model) {
            return Err(EngineError::new(
                "model_not_found",
                "Select a model from the configured provider's catalog.",
            ));
        }
        let caps = self.provider.negotiated_capabilities(model).await?;
        if !caps.streaming() {
            return Err(EngineError::new(
                "unsupported_capability",
                "The selected model does not support chat.",
            ));
        }
        Ok(caps)
    }

    pub(super) async fn model_tools(&self, model: &str) -> Result<bool> {
        Ok(self.model_capabilities(model).await?.model_tools_verified())
    }

    pub(super) async fn prepare_model(&mut self, model: &BoundModel) -> Result<()> {
        let effort = model
            .reasoning_level
            .as_deref()
            .map(str::parse::<ReasoningEffort>)
            .transpose()?;
        self.provider
            .configure_reasoning(&model.model, effort)
            .await
    }
}

impl NativeHost {
    pub(super) fn provider_edit(&self) -> Result<MutexGuard<'_, ()>> {
        self.provider_edit.lock().map_err(|_| unavailable())
    }

    pub(super) fn provider_id(&self) -> Result<String> {
        Ok(self
            .store
            .active_provider_profile()?
            .map_or_else(|| self.launcher_id.clone(), |profile| profile.adapter_id))
    }

    pub(super) fn provider_selection(
        &self,
    ) -> Result<(String, Option<String>, Option<String>, bool)> {
        let _edit = self.provider_edit()?;
        let Some(profile) = self.store.active_provider_profile()? else {
            return Ok((
                self.launcher_id.clone(),
                None,
                self.launcher
                    .as_ref()
                    .ok()
                    .map(ConfiguredProvider::binding_id),
                self.launcher.is_ok(),
            ));
        };
        let binding = profile_binding(&profile);
        let ready = self.resolve_profile(profile.clone()).is_ok();
        Ok((profile.adapter_id, Some(profile.id), Some(binding), ready))
    }

    pub(super) fn active_provider(&self) -> Result<ProviderRoute> {
        self.provider(None)
    }

    pub(super) fn provider(&self, profile_id: Option<&str>) -> Result<ProviderRoute> {
        let _edit = self.provider_edit()?;
        let selected = match profile_id {
            Some(id) => Some(self.store.provider_profile(id)?),
            None => self.store.active_provider_profile()?,
        };
        match selected {
            Some(profile) => self.resolve_profile(profile),
            None => self.launcher_provider(),
        }
    }

    fn launcher_provider(&self) -> Result<ProviderRoute> {
        let provider = self.launcher.clone()?;
        Ok(ProviderRoute {
            binding: provider.binding_id(),
            provider,
            profile: None,
        })
    }

    fn resolve_profile(&self, profile: ProviderProfile) -> Result<ProviderRoute> {
        let kind = profile.adapter_id.parse()?;
        let origin = profile.api_key_origin.as_deref();
        let key = match profile.auth_mode {
            ProviderAuthMode::None => None,
            ProviderAuthMode::ApiKey => Some(self.store.resolve_provider_key(
                &profile.id,
                profile.revision,
                origin.ok_or_else(|| {
                    invalid_credentials("The provider key has no authorized origin.")
                })?,
            )?),
            ProviderAuthMode::EnvVar => Some(read_profile_env(&profile)?),
            ProviderAuthMode::OAuthOfficialUnavailable => {
                return Err(EngineError::new(
                    "provider_oauth_unavailable",
                    oauth_note(kind),
                ))
            }
        };
        let provider = ConfiguredProvider::with_secret(
            kind,
            profile.endpoint.as_deref(),
            key.as_deref(),
            adapter_origin(kind, origin),
        )?;
        Ok(ProviderRoute {
            binding: profile_binding(&profile),
            provider,
            profile: Some(profile),
        })
    }

    // Called under provider_edit when a catalog check was awaited before the
    // operation's last synchronous authorization or commit.
    pub(super) fn require_active_provider(&self, route: &ProviderRoute) -> Result<()> {
        let active = self.store.active_provider_profile()?;
        match (active.as_ref(), route.profile.as_ref()) {
            (None, None) => Ok(()),
            (Some(active), Some(expected))
                if active.id == expected.id && active.revision == expected.revision =>
            {
                Ok(())
            }
            _ => Err(revision_changed()),
        }
    }

    pub(super) fn require_route(&self, route: &ProviderRoute, explicit: bool) -> Result<()> {
        if explicit {
            if let Some(expected) = &route.profile {
                if self.store.provider_profile(&expected.id)?.revision == expected.revision {
                    return Ok(());
                }
            }
            return Err(revision_changed());
        }
        self.require_active_provider(route)
    }

    fn provider_for_request(
        &self,
        id: Option<&str>,
        revision: Option<i64>,
    ) -> Result<ProviderRoute> {
        let _edit = self.provider_edit()?;
        match (id, revision) {
            (None, None) if self.store.active_provider_profile()?.is_none() => {
                self.launcher_provider()
            }
            (Some(id), Some(revision)) => {
                let profile = self.store.provider_profile(id)?;
                if profile.revision != revision {
                    return Err(revision_changed());
                }
                self.resolve_profile(profile)
            }
            _ => Err(revision_changed()),
        }
    }

    fn require_provider_request(&self, route: &ProviderRoute) -> Result<()> {
        let _edit = self.provider_edit()?;
        self.require_route(route, route.profile.is_some())
    }

    fn credential_view(&self, profile: &ProviderProfile) -> Result<ProviderCredentialView> {
        let credential_status =
            if profile.auth_mode == ProviderAuthMode::EnvVar && read_profile_env(profile).is_ok() {
                ProviderCredentialStatus::Configured
            } else {
                self.store
                    .provider_credential_status(&profile.id, profile.revision)?
            };
        Ok(ProviderCredentialView {
            revision: profile.revision,
            has_credential: credential_status == ProviderCredentialStatus::Configured,
            credential_status,
        })
    }

    fn profile_view(&self, profile: ProviderProfile) -> Result<ProviderProfileView> {
        let credential = self.credential_view(&profile)?;
        Ok(ProviderProfileView {
            id: profile.id,
            revision: profile.revision,
            adapter_id: profile.adapter_id,
            display_name: profile.display_name,
            endpoint: profile.endpoint,
            api_key_origin: profile.api_key_origin,
            auth_mode: profile.auth_mode,
            api_key_env: profile.api_key_env,
            default_model: profile.default_model,
            reasoning_level: profile.reasoning_level,
            is_active: profile.is_active,
            updated_at: profile.updated_at,
            has_credential: credential.has_credential,
            credential_status: credential.credential_status,
        })
    }

    fn save_provider_profile(&self, profile: ProviderProfileInput) -> Result<ProviderProfileView> {
        let _edit = self.provider_edit()?;
        let previous = match (profile.id.as_deref(), profile.revision) {
            (None, None) => None,
            (Some(id), Some(revision)) => Some((id, revision)),
            _ => return Err(revision_changed()),
        };
        let kind: ProviderKind = profile.adapter_id.parse()?;
        let mode = endpoint_mode(kind);
        let authenticated = matches!(
            profile.auth_mode,
            ProviderAuthMode::ApiKey | ProviderAuthMode::EnvVar
        );
        if (mode == "loopback" && profile.auth_mode != ProviderAuthMode::None)
            || (matches!(mode, "fixed" | "azure") && profile.auth_mode == ProviderAuthMode::None)
        {
            return Err(invalid_credentials(oauth_note(kind)));
        }
        let endpoint = profile
            .endpoint
            .as_deref()
            .or_else(|| {
                (mode == "loopback")
                    .then(|| kind.default_endpoint())
                    .flatten()
            })
            .map(|value| normalized_address(value, false))
            .transpose()?;
        let supplied_origin = profile
            .api_key_origin
            .as_deref()
            .map(|value| normalized_address(value, true))
            .transpose()?;
        let origin = kind
            .official_origin()
            .map(str::to_owned)
            .or(supplied_origin.clone());
        if mode == "fixed" && supplied_origin.is_some() && origin != supplied_origin {
            return Err(invalid_credentials(
                "The credential must use this provider's official origin.",
            ));
        }
        let env_name = profile.api_key_env;
        match (profile.auth_mode, env_name.as_deref()) {
            (ProviderAuthMode::EnvVar, Some(name))
                if env_key_allowed(kind, endpoint.as_deref(), origin.as_deref(), name) => {}
            (ProviderAuthMode::EnvVar, _) => return Err(invalid_credentials(
                "Use the provider's listed API key variable or a matching launcher-approved binding.",
            )),
            (_, None) => {}
            _ => return Err(invalid_credentials("Choose environment authentication to name a key variable.")),
        }
        let validation_origin = adapter_origin(kind, origin.as_deref());
        let oauth_azure_origin = (kind == ProviderKind::Azure
            && profile.auth_mode == ProviderAuthMode::OAuthOfficialUnavailable)
            .then(|| {
                endpoint
                    .as_deref()
                    .and_then(|endpoint| Url::parse(endpoint).ok())
                    .map(|url| url.origin().ascii_serialization())
            })
            .flatten();
        ConfiguredProvider::validate_profile(
            kind,
            endpoint.as_deref(),
            if authenticated {
                validation_origin
            } else {
                oauth_azure_origin.as_deref()
            },
            authenticated,
        )?;
        if !authenticated && supplied_origin.is_some() {
            return Err(invalid_credentials(
                "Choose key authentication to bind a credential origin.",
            ));
        }
        let origin = if authenticated { origin } else { None };
        let stored = previous
            .map(|(id, _)| self.store.provider_profile(id))
            .transpose()?;
        let same_destination = stored.as_ref().is_some_and(|old| {
            old.adapter_id == kind.id()
                && old.endpoint == endpoint
                && old.api_key_origin == origin
                && old.auth_mode == profile.auth_mode
                && old.api_key_env == env_name
        });
        let (default_model, reasoning_level) = stored
            .filter(|_| same_destination)
            .map_or((None, None), |old| (old.default_model, old.reasoning_level));
        let saved = self.store.save_provider_profile(
            previous,
            ProviderProfileDraft {
                adapter_id: kind.id().to_owned(),
                display_name: profile.display_name,
                endpoint,
                api_key_origin: origin,
                auth_mode: profile.auth_mode,
                api_key_env: env_name,
                default_model,
                reasoning_level,
            },
        );
        if let Some((id, _)) = previous.filter(|_| !same_destination) {
            self.cancel_changed_profile_runs(id, &saved);
        }
        let saved = saved?;
        self.profile_view(saved)
    }

    fn set_provider_key(
        &self,
        id: &str,
        revision: i64,
        key: &str,
        expires_at: Option<i64>,
    ) -> Result<ProviderCredentialView> {
        let _edit = self.provider_edit()?;
        let profile = self.store.provider_profile(id)?;
        if profile.revision != revision {
            return Err(revision_changed());
        }
        if profile.auth_mode != ProviderAuthMode::ApiKey {
            return Err(invalid_credentials(
                "Choose API key authentication before storing a key.",
            ));
        }
        let origin = profile
            .api_key_origin
            .as_deref()
            .ok_or_else(|| invalid_credentials("The provider key has no authorized origin."))?;
        let kind = profile.adapter_id.parse()?;
        ConfiguredProvider::with_secret(
            kind,
            profile.endpoint.as_deref(),
            Some(key),
            adapter_origin(kind, Some(origin)),
        )?;
        let updated = self
            .store
            .rotate_provider_key(id, revision, origin, key, expires_at);
        self.cancel_changed_profile_runs(id, &updated);
        let updated = updated?;
        self.credential_view(&updated)
    }

    fn cancel_changed_profile_runs<T>(&self, id: &str, change: &Result<T>) {
        if change.is_ok()
            || change
                .as_ref()
                .is_err_and(|err| err.code == "provider_credential_cleanup")
        {
            self.cancel_profile_runs(id);
        }
    }

    pub(super) async fn models(&self) -> Result<Vec<String>> {
        let route = self.active_provider()?;
        self.checked_models(&route, route.models().await)
    }

    pub(super) fn checked_models(
        &self,
        route: &ProviderRoute,
        models: Result<Vec<String>>,
    ) -> Result<Vec<String>> {
        let _edit = self.provider_edit()?;
        self.require_active_provider(route)?;
        if route.is_ollama() {
            *self
                .study_ollama_catalog
                .lock()
                .map_err(|_| unavailable())? = models
                .as_ref()
                .ok()
                .map(|models| (route.binding().to_owned(), models.clone()));
        }
        models
    }

    pub(super) async fn select_model(&self, project: &str, model: &str) -> Result<Selection> {
        let route = self.active_provider()?;
        let selection = self.store.selection()?;
        let reasoning = selection
            .projects
            .iter()
            .find(|selected| {
                selected.id == project
                    && selected.model.as_deref() == Some(model)
                    && selected.model_binding.as_deref() == Some(route.binding())
            })
            .and_then(|selected| selected.reasoning_level.as_deref());
        self.pin_model(&route, project, model, reasoning).await
    }

    async fn pin_model(
        &self,
        route: &ProviderRoute,
        project: &str,
        model: &str,
        reasoning: Option<&str>,
    ) -> Result<Selection> {
        self.store.require_project(project)?;
        let models = self.checked_models(route, route.models().await)?;
        let caps = route.catalog_capabilities(model, &models).await?;
        if let Some(reasoning) = reasoning {
            if !caps
                .reasoning_efforts()
                .iter()
                .any(|effort| effort.as_str() == reasoning)
            {
                return Err(EngineError::new(
                    "unsupported_reasoning_level",
                    "Choose a reasoning level supported by this model.",
                ));
            }
        }
        let _edit = self.provider_edit()?;
        self.require_active_provider(route)?;
        let tools = caps.model_tools_verified();
        match &route.profile {
            Some(profile) => self.store.select_provider_model(
                &profile.id,
                profile.revision,
                project,
                model,
                tools,
                route.binding(),
                reasoning,
            ),
            None => self
                .store
                .select_bound_model(project, model, tools, Some(route.binding())),
        }
    }
}

#[tauri::command]
pub(crate) async fn native_provider_catalog() -> Vec<ProviderAdapterView> {
    catalog()
}

#[tauri::command]
pub(crate) async fn native_list_provider_profiles(
    app: AppHandle,
) -> Result<Vec<ProviderProfileView>> {
    let owner = host(&app)?;
    let _edit = owner.provider_edit()?;
    owner
        .store
        .list_provider_profiles()?
        .into_iter()
        .map(|profile| owner.profile_view(profile))
        .collect()
}

#[tauri::command]
pub(crate) fn native_save_provider_profile(
    app: AppHandle,
    request: Request<'_>,
) -> Result<ProviderProfileView> {
    let args: SaveProfileArgs = provider_args(request.body())?;
    host(&app)?.save_provider_profile(args.profile)
}

#[tauri::command]
pub(crate) fn native_remove_provider_profile(
    app: AppHandle,
    request: Request<'_>,
) -> Result<Snapshot> {
    let pin: ProfilePin = provider_args(request.body())?;
    let owner = host(&app)?;
    let _edit = owner.provider_edit()?;
    let removed = owner
        .store
        .remove_provider_profile(&pin.profile_id, pin.revision);
    owner.cancel_changed_profile_runs(&pin.profile_id, &removed);
    removed?;
    drop(_edit);
    owner.snapshot(owner.store.selection()?)
}

#[tauri::command]
pub(crate) fn native_activate_provider_profile(
    app: AppHandle,
    request: Request<'_>,
) -> Result<Snapshot> {
    let pin: ProfilePin = provider_args(request.body())?;
    let owner = host(&app)?;
    let _edit = owner.provider_edit()?;
    owner
        .store
        .activate_provider_profile(&pin.profile_id, pin.revision)?;
    drop(_edit);
    owner.snapshot(owner.store.selection()?)
}

#[tauri::command]
pub(crate) fn native_set_provider_key(
    app: AppHandle,
    request: Request<'_>,
) -> Result<ProviderCredentialView> {
    let args: SetKeyArgs = provider_args(request.body())?;
    host(&app)?.set_provider_key(
        &args.profile_id,
        args.revision,
        &args.api_key,
        args.expires_at,
    )
}

#[tauri::command]
pub(crate) fn native_revoke_provider_key(
    app: AppHandle,
    request: Request<'_>,
) -> Result<ProviderCredentialView> {
    let pin: ProfilePin = provider_args(request.body())?;
    let owner = host(&app)?;
    let _edit = owner.provider_edit()?;
    let updated = owner
        .store
        .revoke_provider_key(&pin.profile_id, pin.revision);
    owner.cancel_changed_profile_runs(&pin.profile_id, &updated);
    owner.credential_view(&updated?)
}

#[tauri::command]
pub(crate) async fn native_test_provider_connection(
    app: AppHandle,
    request: Request<'_>,
) -> Result<ProviderConnectionView> {
    let pin: OptionalProfilePin = provider_args(request.body())?;
    let owner = host(&app)?;
    let route = owner.provider_for_request(pin.profile_id.as_deref(), pin.revision)?;
    let model_count = route.models().await?.len();
    owner.require_provider_request(&route)?;
    Ok(ProviderConnectionView { model_count })
}

#[tauri::command]
pub(crate) async fn native_discover_provider_models(
    app: AppHandle,
    request: Request<'_>,
) -> Result<Vec<ProviderModelView>> {
    let pin: OptionalProfilePin = provider_args(request.body())?;
    let owner = host(&app)?;
    let route = owner.provider_for_request(pin.profile_id.as_deref(), pin.revision)?;
    let mut models = Vec::new();
    for (id, caps) in route.provider.discover_models().await? {
        if !caps.streaming() {
            continue;
        }
        let reasoning_levels: Vec<_> = caps
            .reasoning_efforts()
            .iter()
            .map(|effort| effort.as_str().to_owned())
            .collect();
        models.push(ProviderModelView {
            id,
            supports_tools: caps.model_tools_verified(),
            supports_reasoning_level: !reasoning_levels.is_empty(),
            supports_structured_output: caps.model_structured_output_verified(),
            supports_image_input: caps.model_image_input_verified(),
            context_window: caps.context_window(),
            reasoning_levels,
        });
    }
    owner.require_provider_request(&route)?;
    Ok(models)
}

#[tauri::command]
pub(crate) async fn native_select_provider_model(
    app: AppHandle,
    request: Request<'_>,
) -> Result<Snapshot> {
    let args: SelectModelArgs = provider_args(request.body())?;
    let owner = host(&app)?;
    let route = owner.active_provider()?;
    if !route
        .profile
        .as_ref()
        .is_some_and(|profile| profile.id == args.profile_id && profile.revision == args.revision)
    {
        return Err(revision_changed());
    }
    let selection = owner
        .pin_model(
            &route,
            &args.project_id,
            &args.model,
            args.reasoning_level.as_deref(),
        )
        .await?;
    owner.snapshot(selection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::test_storage_helper;
    use serde_json::json;

    #[test]
    fn chatgpt_oauth_route_exposes_the_subscription_binding_and_text_capabilities() {
        tauri::async_runtime::block_on(async {
            let route = ProviderRoute::chatgpt_oauth("gpt-6-luna");
            assert_eq!(route.binding(), "chatgpt_oauth");
            assert_eq!(route.adapter().id(), route.binding());
            let caps = route.model_capabilities("gpt-6-luna").await.unwrap();
            assert!(caps.streaming());
            assert!(!caps.model_tools_verified());
            assert!(route.model_capabilities("other-model").await.is_err());
        });
    }

    fn input(kind: &str, auth_mode: ProviderAuthMode) -> ProviderProfileInput {
        ProviderProfileInput {
            id: None,
            revision: None,
            adapter_id: kind.to_owned(),
            display_name: "Test provider".to_owned(),
            endpoint: None,
            api_key_origin: None,
            auth_mode,
            api_key_env: None,
        }
    }

    #[test]
    fn official_and_custom_auth_cannot_redirect_a_launcher_secret() {
        assert!(env_key_allowed(
            ProviderKind::Anthropic,
            None,
            None,
            "ANTHROPIC_API_KEY"
        ));
        assert!(!env_key_allowed(
            ProviderKind::OpenAiCompatible,
            Some("https://unrelated.invalid/v1"),
            Some("https://unrelated.invalid"),
            "ANTHROPIC_API_KEY"
        ));
        let error = normalized_address("https://user:fixture-secret@unrelated.invalid/v1", false)
            .unwrap_err();
        assert!(!error.to_string().contains("fixture-secret"));
    }

    #[test]
    fn malformed_ipc_does_not_reflect_submitted_values() {
        const CANARY: &str = "athena-ipc-fixture-canary-Qcbv123z";
        let key =
            InvokeBody::Json(json!({"profileId":"fixture","revision":CANARY,"apiKey":CANARY}));
        let draft = InvokeBody::Json(json!({"profile":{"adapterId":"ollama",
            "displayName":"fixture", "authMode":CANARY}}));
        let unknown =
            InvokeBody::Json(json!({"profileId":"fixture","revision":1, (CANARY): CANARY}));
        let errors = [
            provider_args::<SetKeyArgs>(&key).err().unwrap(),
            provider_args::<SaveProfileArgs>(&draft).err().unwrap(),
            provider_args::<ProfilePin>(&unknown).err().unwrap(),
        ];
        assert!(errors
            .iter()
            .all(|error| error.code == "invalid_provider_input"));
        assert!(!serde_json::to_string(&errors).unwrap().contains(CANARY));
    }

    #[test]
    fn credential_replies_and_errors_never_serialize_the_key() {
        const CANARY: &str = "athena-provider-fixture-canary-Nl1H5x3z";
        let root = tempfile::tempdir().unwrap();
        let host = NativeHost::with_launcher(
            &root.path().join("private/workspace.sqlite"),
            test_storage_helper(),
            Err(invalid_credentials("The launcher key is unavailable.")),
        )
        .unwrap();
        let profile = host
            .save_provider_profile(input("openai-responses", ProviderAuthMode::ApiKey))
            .unwrap();
        assert_eq!(
            profile.api_key_origin.as_deref(),
            Some("https://api.openai.com")
        );
        assert_eq!(profile.credential_status, ProviderCredentialStatus::Missing);
        let saved = host
            .set_provider_key(&profile.id, profile.revision, CANARY, None)
            .unwrap();
        assert!(saved.has_credential);
        let error = host
            .set_provider_key(&profile.id, profile.revision, CANARY, None)
            .err()
            .unwrap();
        assert_eq!(error.code, "provider_profile_changed");
        let active = host
            .store
            .activate_provider_profile(&profile.id, saved.revision)
            .unwrap();
        let boot = host.snapshot(host.store.selection().unwrap()).unwrap();
        assert_eq!(
            boot.active_provider_profile_id.as_deref(),
            Some(profile.id.as_str())
        );
        let route = host.active_provider().unwrap();
        let running = host
            .reserve_for_provider(&route, "fixture-run", 1, None)
            .unwrap();
        let unrelated = host.reserve("unrelated-run").unwrap();
        let profile_reply = host.profile_view(active.clone()).unwrap();
        let revoked = host.store.revoke_provider_key(&profile.id, active.revision);
        host.cancel_changed_profile_runs(&profile.id, &revoked);
        assert!(running.cancel.is_cancelled());
        assert!(!unrelated.cancel.is_cancelled());
        let revoked = host.credential_view(&revoked.unwrap()).unwrap();
        assert_eq!(revoked.credential_status, ProviderCredentialStatus::Revoked);
        assert!(!revoked.has_credential);
        assert!(host.active_provider().is_err());
        let replies = json!([
            profile,
            saved,
            error,
            boot,
            profile_reply,
            revoked,
            catalog()
        ]);
        assert!(!replies.to_string().contains(CANARY));

        let unavailable = host
            .save_provider_profile(input(
                "anthropic",
                ProviderAuthMode::OAuthOfficialUnavailable,
            ))
            .unwrap();
        assert_eq!(
            unavailable.credential_status,
            ProviderCredentialStatus::Unavailable
        );
        assert_eq!(
            serde_json::to_value(&unavailable).unwrap()["authMode"],
            "oauth_official_unavailable"
        );
    }

    #[test]
    fn admission_rejects_a_project_model_changed_after_provider_resolution() {
        let root = tempfile::tempdir().unwrap();
        let host = NativeHost::open(
            &root.path().join("private/workspace.sqlite"),
            test_storage_helper(),
            "http://127.0.0.1:1",
        )
        .unwrap();
        host.store.create_project("p", "Project").unwrap();
        host.store.create_session("p", "s", "Conversation").unwrap();
        host.store.select_model("p", "before", false).unwrap();
        let route = host.active_provider().unwrap();
        let pending = host.session_model(&route, "p", "s").unwrap();
        host.store.select_model("p", "after", false).unwrap();
        let result = host.reserve_for_provider(&route, "s", 1, Some(("p", &pending)));
        assert_eq!(result.err().unwrap().code, "model_binding_changed");
        assert!(host.activity().unwrap().sessions.is_empty());
    }

    #[test]
    fn adapter_catalog_covers_every_native_selection() {
        let ids = catalog()
            .into_iter()
            .map(|adapter| adapter.adapter_id)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            ids,
            ProviderKind::ALL.iter().map(|kind| kind.id()).collect()
        );
    }
}

#[cfg(all(test, unix))]
#[test]
fn profile_switch_revalidates_project_binding_and_routes_the_stream() {
    use super::test_http::{reply, request};
    use serde_json::Value;
    use std::{io::Write, net::TcpListener, thread, time::Duration};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        let models = r#"{"data":[{"id":"same-model"}]}"#;
        reply(request(&listener, "/v1/models").0, models);
        reply(request(&listener, "/v1/models").0, models);
        let (mut stream, body) = request(&listener, "/v1/chat/completions");
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["model"], "same-model");
        assert!(request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["role"] == "user" && item["content"] == "Route this conversation."));
        let data = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Selected route.\"},",
            "\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        );
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\n{}",
            data.len(), data).unwrap();
    });
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("private/workspace.sqlite");
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let owner = NativeHost::open(&db, None, "http://127.0.0.1:1").unwrap();
            owner.store.create_project("p", "Project").unwrap();
            owner
                .store
                .create_session("p", "s", "Conversation")
                .unwrap();
            owner.store.select_model("p", "same-model", false).unwrap();

            let profile = owner
                .save_provider_profile(ProviderProfileInput {
                    id: None,
                    revision: None,
                    adapter_id: "openai-compatible".to_owned(),
                    display_name: "Loopback provider".to_owned(),
                    endpoint: Some(endpoint),
                    api_key_origin: None,
                    auth_mode: ProviderAuthMode::None,
                    api_key_env: None,
                })
                .unwrap();
            let selected = owner
                .store
                .activate_provider_profile(&profile.id, profile.revision)
                .unwrap();
            let boot = owner.snapshot(owner.store.selection().unwrap()).unwrap();
            assert_eq!(boot.provider_id, "openai-compatible");
            assert!(boot.selection.projects[0].model.is_none());
            let err = owner
                .send("p".into(), "s".into(), "Old model".into(), |_, _| {})
                .await
                .err()
                .unwrap();
            assert_eq!(err.code, "model_binding_changed");
            let route = owner
                .provider_for_request(Some(&selected.id), Some(selected.revision))
                .unwrap();
            assert_eq!(route.models().await.unwrap(), ["same-model"]);
            owner
                .pin_model(&route, "p", "same-model", None)
                .await
                .unwrap();
            assert!(owner.require_provider_request(&route).is_err());
            let boot = owner.snapshot(owner.store.selection().unwrap()).unwrap();
            assert_eq!(
                boot.selection.projects[0].model.as_deref(),
                Some("same-model")
            );

            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            owner
                .send(
                    "p".into(),
                    "s".into(),
                    "Route this conversation.".into(),
                    move |_, event| tx.send(event.clone()).unwrap(),
                )
                .await
                .unwrap();
            while let Some(event) = events.recv().await {
                assert_ne!(event.kind, "run.failed");
                if event.kind == "run.completed" {
                    break;
                }
            }
            let replay = owner.replay("p", "s", 0, None).unwrap();
            assert!(replay
                .events
                .iter()
                .any(|event| event.payload["text"] == "Selected route."));
            drop(owner);
            let reopened = NativeHost::open(&db, None, "http://127.0.0.1:1").unwrap();
            let boot = reopened
                .snapshot(reopened.store.selection().unwrap())
                .unwrap();
            assert_eq!(
                boot.active_provider_profile_id.as_deref(),
                Some(profile.id.as_str())
            );
            assert_eq!(
                boot.selection.projects[0].model.as_deref(),
                Some("same-model")
            );
        })
        .await
        .unwrap();
    });
    fixture.join().unwrap();
}
