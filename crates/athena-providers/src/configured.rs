//! Shared host-side provider selection. API keys are resolved only by a trusted caller.
use crate::{
    Anthropic, BoundBearer, ChatCompletionsPreset, CompatibleCapabilities, Gemini,
    ModelCapabilities, Ollama, OpenAiCompatible, OpenAiResponses, ReasoningEffort,
};
use athena_core::{EngineError, Provider};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Ollama,
    OpenAiCompatible,
    OpenAiChatCompletions,
    OpenAiResponses,
    Azure,
    OpenRouter,
    DeepSeek,
    Xai,
    Groq,
    Mistral,
    LlamaCpp,
    LmStudio,
    MlxLm,
    Anthropic,
    Gemini,
}

impl ProviderKind {
    pub const ALL: &'static [Self] = &[
        Self::Ollama,
        Self::OpenAiCompatible,
        Self::OpenAiChatCompletions,
        Self::OpenAiResponses,
        Self::Azure,
        Self::OpenRouter,
        Self::DeepSeek,
        Self::Xai,
        Self::Groq,
        Self::Mistral,
        Self::LlamaCpp,
        Self::LmStudio,
        Self::MlxLm,
        Self::Anthropic,
        Self::Gemini,
    ];

    pub const NAMES: &'static [&'static str] = &[
        "ollama",
        "openai-compatible",
        "openai-chat-completions",
        "openai",
        "openai-responses",
        "azure",
        "openrouter",
        "deepseek",
        "xai",
        "groq",
        "mistral",
        "llama-cpp",
        "lm-studio",
        "mlx-lm",
        "mlx",
        "anthropic",
        "gemini",
    ];

    pub fn id(self) -> &'static str {
        match self.chat_preset() {
            Some(preset) => preset.id(),
            None => match self {
                Self::Ollama => "ollama",
                Self::OpenAiCompatible => "openai-compatible",
                Self::OpenAiResponses => "openai-responses",
                Self::Azure => "azure",
                Self::Anthropic => "anthropic",
                Self::Gemini => "gemini",
                _ => unreachable!(),
            },
        }
    }

    pub fn official_origin(self) -> Option<&'static str> {
        let base = match self {
            Self::Anthropic => crate::anthropic::ORIGIN,
            Self::Gemini => crate::gemini::ORIGIN,
            Self::OpenAiResponses => crate::responses::ORIGIN,
            kind => kind.chat_preset()?.official_base()?,
        };
        let authority_end = base["https://".len()..]
            .find('/')
            .map_or(base.len(), |index| index + "https://".len());
        Some(&base[..authority_end])
    }

    pub fn default_endpoint(self) -> Option<&'static str> {
        match self {
            Self::Ollama => Some("http://127.0.0.1:11434"),
            Self::LlamaCpp | Self::MlxLm => Some("http://127.0.0.1:8080/v1"),
            Self::LmStudio => Some("http://127.0.0.1:1234/v1"),
            _ => None,
        }
    }

    fn chat_preset(self) -> Option<ChatCompletionsPreset> {
        Some(match self {
            Self::OpenAiChatCompletions => ChatCompletionsPreset::OpenAi,
            Self::OpenRouter => ChatCompletionsPreset::OpenRouter,
            Self::DeepSeek => ChatCompletionsPreset::DeepSeek,
            Self::Xai => ChatCompletionsPreset::Xai,
            Self::Groq => ChatCompletionsPreset::Groq,
            Self::Mistral => ChatCompletionsPreset::Mistral,
            Self::LlamaCpp => ChatCompletionsPreset::LlamaCpp,
            Self::LmStudio => ChatCompletionsPreset::LmStudio,
            Self::MlxLm => ChatCompletionsPreset::MlxLm,
            _ => return None,
        })
    }
}

impl FromStr for ProviderKind {
    type Err = EngineError;
    fn from_str(name: &str) -> Result<Self, EngineError> {
        Ok(match name {
            "ollama" => Self::Ollama,
            "openai-compatible" => Self::OpenAiCompatible,
            "openai-chat-completions" | "openai" => Self::OpenAiChatCompletions,
            "openai-responses" => Self::OpenAiResponses,
            "azure" => Self::Azure,
            "openrouter" => Self::OpenRouter,
            "deepseek" => Self::DeepSeek,
            "xai" => Self::Xai,
            "groq" => Self::Groq,
            "mistral" => Self::Mistral,
            "llama-cpp" => Self::LlamaCpp,
            "lm-studio" => Self::LmStudio,
            "mlx-lm" | "mlx" => Self::MlxLm,
            "anthropic" => Self::Anthropic,
            "gemini" => Self::Gemini,
            _ => {
                return Err(EngineError::new(
                    "invalid_provider",
                    "Unknown native provider selection.",
                ))
            }
        })
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ProviderCapabilities {
    Ollama(ModelCapabilities),
    Compatible(CompatibleCapabilities),
}

impl ProviderCapabilities {
    pub fn streaming(&self) -> bool {
        match self {
            Self::Ollama(c) => c.streaming,
            Self::Compatible(c) => c.adapter.streaming,
        }
    }

    pub fn model_tools_verified(&self) -> bool {
        match self {
            Self::Ollama(c) => c.tools,
            Self::Compatible(c) => c.model_capabilities_verified && c.adapter.tools,
        }
    }

    pub fn model_structured_output_verified(&self) -> bool {
        match self {
            Self::Ollama(c) => c.structured_output,
            Self::Compatible(c) => c.model_capabilities_verified && c.adapter.structured_output,
        }
    }

    pub fn model_image_input_verified(&self) -> bool {
        match self {
            Self::Ollama(c) => c.image_input,
            Self::Compatible(c) => c.model_capabilities_verified && c.adapter.image_input,
        }
    }

    pub fn context_window(&self) -> Option<u64> {
        self.model().model_context_window
    }

    pub fn reasoning_efforts(&self) -> &[ReasoningEffort] {
        &self.model().reasoning_efforts
    }

    fn model(&self) -> &ModelCapabilities {
        match self {
            Self::Ollama(c) => c,
            Self::Compatible(c) => &c.adapter,
        }
    }
}

#[derive(Clone)]
pub enum ConfiguredProvider {
    Ollama(Ollama),
    OpenAiCompatible(OpenAiCompatible),
    OpenAiResponses(OpenAiResponses),
    Anthropic(Anthropic),
    Gemini(Gemini),
}

impl ConfiguredProvider {
    pub fn new(
        kind: ProviderKind,
        endpoint: Option<&str>,
        api_key_env: Option<&str>,
        api_key_origin: Option<&str>,
    ) -> Result<Self, EngineError> {
        Self::build(
            kind,
            endpoint,
            api_key_env.map(Credential::Environment),
            api_key_origin,
        )
    }

    pub fn with_secret(
        kind: ProviderKind,
        endpoint: Option<&str>,
        api_key: Option<&str>,
        api_key_origin: Option<&str>,
    ) -> Result<Self, EngineError> {
        Self::build(
            kind,
            endpoint.or(kind.default_endpoint()),
            api_key.map(Credential::Secret),
            api_key_origin,
        )
    }

    /// Validates the destination and credential binding without a secret or any network request.
    pub fn validate_profile(
        kind: ProviderKind,
        endpoint: Option<&str>,
        api_key_origin: Option<&str>,
        authenticated: bool,
    ) -> Result<(), EngineError> {
        let requires_key = kind.official_origin().is_some() || kind == ProviderKind::Azure;
        Self::with_secret(
            kind,
            endpoint,
            (authenticated || requires_key).then_some("profile-validation-placeholder"),
            api_key_origin,
        )
        .map(drop)
    }

    fn build(
        kind: ProviderKind,
        endpoint: Option<&str>,
        credential: Option<Credential<'_>>,
        api_key_origin: Option<&str>,
    ) -> Result<Self, EngineError> {
        let require_key = || {
            credential
                .ok_or_else(|| {
                    EngineError::new(
                        "invalid_credentials",
                        "This provider requires an explicit API key.",
                    )
                })?
                .read()
        };
        if let Some(preset) = kind.chat_preset() {
            let key = if preset.official_base().is_some() {
                if endpoint.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_endpoint",
                        "This provider uses its fixed official HTTPS API base",
                    ));
                }
                Some(require_key()?)
            } else {
                if credential.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Local Chat Completions providers use unauthenticated loopback HTTP",
                    ));
                }
                None
            };
            return OpenAiCompatible::for_preset(preset, endpoint, key.as_deref())
                .map(Self::OpenAiCompatible);
        }
        match kind {
            ProviderKind::Ollama => {
                if credential.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "The Ollama provider uses local unauthenticated HTTP",
                    ));
                }
                Ollama::new(endpoint.unwrap_or("http://127.0.0.1:11434")).map(Self::Ollama)
            }
            ProviderKind::OpenAiCompatible => {
                let endpoint = endpoint.ok_or_else(|| {
                    EngineError::new("invalid_endpoint", "Specify the Chat Completions API base")
                })?;
                if credential.is_some() != api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Authorize the HTTPS origin for the supplied API key.",
                    ));
                }
                let token = credential.map(Credential::read).transpose()?;
                let bearer = api_key_origin
                    .zip(token.as_deref())
                    .map(|(origin, token)| BoundBearer { origin, token });
                OpenAiCompatible::new(endpoint, bearer).map(Self::OpenAiCompatible)
            }
            ProviderKind::Azure => {
                let endpoint = endpoint.ok_or_else(|| {
                    EngineError::new(
                        "invalid_endpoint",
                        "Specify the Azure resource origin or /openai/v1 base",
                    )
                })?;
                let origin = api_key_origin.ok_or_else(|| {
                    EngineError::new(
                        "invalid_credentials",
                        "Authorize the HTTPS origin for the Azure resource API key",
                    )
                })?;
                OpenAiCompatible::for_azure(endpoint, origin, &require_key()?)
                    .map(Self::OpenAiCompatible)
            }
            ProviderKind::Anthropic | ProviderKind::Gemini | ProviderKind::OpenAiResponses => {
                if endpoint.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_endpoint",
                        "This provider's API key is bound to its built-in official origin.",
                    ));
                }
                let key = require_key()?;
                match kind {
                    ProviderKind::Anthropic => Anthropic::new(&key).map(Self::Anthropic),
                    ProviderKind::Gemini => Gemini::new(&key).map(Self::Gemini),
                    ProviderKind::OpenAiResponses => {
                        OpenAiResponses::new(&key).map(Self::OpenAiResponses)
                    }
                    _ => unreachable!(),
                }
            }
            _ => unreachable!(),
        }
    }

    pub fn adapter(&self) -> &dyn Provider {
        match self {
            Self::Ollama(provider) => provider,
            Self::OpenAiCompatible(provider) => provider,
            Self::OpenAiResponses(provider) => provider,
            Self::Anthropic(provider) => provider,
            Self::Gemini(provider) => provider,
        }
    }
}

#[derive(Clone, Copy)]
enum Credential<'a> {
    Environment(&'a str),
    Secret(&'a str),
}

impl<'a> Credential<'a> {
    fn read(self) -> Result<Cow<'a, str>, EngineError> {
        match self {
            Self::Environment(name) => read_key(name).map(Cow::Owned),
            Self::Secret(key) => Ok(Cow::Borrowed(key)),
        }
    }
}

fn read_key(name: &str) -> Result<String, EngineError> {
    if name.is_empty() || name.contains(['=', '\0']) {
        return Err(EngineError::new(
            "invalid_credentials",
            "Invalid API key variable name.",
        ));
    }
    std::env::var(name).map_err(|_| {
        EngineError::new(
            "invalid_credentials",
            "The selected API key variable is missing or invalid.",
        )
    })
}

impl ConfiguredProvider {
    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        match self {
            Self::Ollama(p) => p.models().await,
            Self::OpenAiCompatible(p) => p.models().await,
            Self::OpenAiResponses(p) => p.models().await,
            Self::Anthropic(p) => p.models().await,
            Self::Gemini(p) => p.models().await,
        }
    }

    pub async fn capabilities(&self, model: &str) -> Result<ProviderCapabilities, EngineError> {
        match self {
            Self::Ollama(p) => p
                .capabilities(model)
                .await
                .map(ProviderCapabilities::Ollama),
            Self::OpenAiCompatible(p) => {
                p.capabilities(model).map(ProviderCapabilities::Compatible)
            }
            Self::OpenAiResponses(p) => p.capabilities(model).map(ProviderCapabilities::Compatible),
            Self::Anthropic(p) => p.capabilities(model).map(ProviderCapabilities::Compatible),
            Self::Gemini(p) => p.capabilities(model).map(ProviderCapabilities::Compatible),
        }
    }

    /// Read one catalog and include its model-specific signals where available.
    pub async fn discover_models(
        &self,
    ) -> Result<Vec<(String, ProviderCapabilities)>, EngineError> {
        let entries = match self {
            Self::OpenAiCompatible(p) => p.discover_models().await?,
            Self::Anthropic(p) => p.discover_models().await?,
            Self::Gemini(p) => p.discover_models().await?,
            Self::Ollama(_) | Self::OpenAiResponses(_) => {
                let mut models = self.models().await?;
                models.sort_unstable();
                models.dedup();
                let mut entries = Vec::with_capacity(models.len());
                for model in models {
                    match self.capabilities(&model).await {
                        Ok(caps) => entries.push((model, caps)),
                        Err(error)
                            if matches!(
                                error.code,
                                "invalid_model" | "unsupported_model" | "provider_not_found"
                            ) => {}
                        Err(error) => return Err(error),
                    }
                }
                return Ok(entries);
            }
        };
        Ok(entries
            .into_iter()
            .map(|(model, caps)| (model, ProviderCapabilities::Compatible(caps)))
            .collect())
    }

    pub async fn negotiated_capabilities(
        &self,
        model: &str,
    ) -> Result<ProviderCapabilities, EngineError> {
        match self {
            Self::Ollama(_) | Self::OpenAiResponses(_) => self.capabilities(model).await,
            Self::OpenAiCompatible(p) => p
                .negotiated_capabilities(model)
                .await
                .map(ProviderCapabilities::Compatible),
            Self::Anthropic(p) => p
                .negotiated_capabilities(model)
                .await
                .map(ProviderCapabilities::Compatible),
            Self::Gemini(p) => p
                .negotiated_capabilities(model)
                .await
                .map(ProviderCapabilities::Compatible),
        }
    }

    pub async fn configure_reasoning(
        &mut self,
        model: &str,
        effort: Option<ReasoningEffort>,
    ) -> Result<(), EngineError> {
        if let Some(effort) = effort {
            let capabilities = self.negotiated_capabilities(model).await?;
            if !capabilities.reasoning_efforts().contains(&effort) {
                return Err(crate::reasoning::unsupported());
            }
        }
        let setting = effort.map(|effort| (model.to_owned(), effort));
        match self {
            Self::Ollama(p) => p.reasoning = setting,
            Self::OpenAiCompatible(p) => p.reasoning = setting,
            Self::OpenAiResponses(p) => p.reasoning = setting,
            Self::Anthropic(p) => p.reasoning = setting,
            Self::Gemini(p) => p.reasoning = setting,
        }
        Ok(())
    }

    /// A non-secret selection namespace. Changing a host-controlled destination
    /// requires a new model selection, even when the new catalog uses the same ID.
    pub fn binding_id(&self) -> String {
        let base = match self {
            Self::Ollama(p) => p.endpoint(),
            Self::OpenAiCompatible(p) => p.endpoint(),
            _ => "official",
        };
        let mut digest = Sha256::new();
        digest.update(self.adapter().id());
        digest.update([0]);
        digest.update(base);
        format!("{:x}", digest.finalize())
    }
}

/// Configure the native desktop from the trusted launcher process. Model discovery
/// and selection in the renderer never supply an endpoint or a secret reference.
pub fn desktop_provider() -> Result<ConfiguredProvider, EngineError> {
    fn setting(name: &str) -> Result<Option<String>, EngineError> {
        match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(_) => Err(EngineError::new(
                "invalid_configuration",
                "Native provider configuration must be valid UTF-8.",
            )),
        }
    }
    let kind = setting("ATHENA_NATIVE_PROVIDER")?
        .as_deref()
        .unwrap_or("ollama")
        .parse()?;
    let mut endpoint = setting("ATHENA_NATIVE_PROVIDER_ENDPOINT")?;
    if kind == ProviderKind::Ollama && endpoint.is_none() {
        endpoint = setting("ATHENA_OLLAMA_ENDPOINT")?;
    }
    ConfiguredProvider::new(
        kind,
        endpoint.as_deref(),
        setting("ATHENA_NATIVE_API_KEY_ENV")?.as_deref(),
        setting("ATHENA_NATIVE_API_KEY_ORIGIN")?.as_deref(),
    )
}
