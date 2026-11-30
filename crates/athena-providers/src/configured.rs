//! Shared host-side provider selection. API keys are resolved only by a trusted caller.
use crate::{
    Anthropic, BoundBearer, ChatCompletionsPreset, CompatibleCapabilities, Gemini,
    ModelCapabilities, Ollama, OpenAiCompatible, OpenAiResponses,
};
use athena_core::{EngineError, Provider};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::str::FromStr;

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
}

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
        let compatible = |preset: ChatCompletionsPreset| {
            let key = if preset.official_base().is_some() {
                if endpoint.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_endpoint",
                        "This provider uses its fixed official HTTPS API base",
                    ));
                }
                Some(read_key(api_key_env.ok_or_else(|| {
                    EngineError::new(
                        "invalid_credentials",
                        "Specify the name of the host environment variable holding this provider’s API key",
                    )
                })?)?)
            } else {
                if api_key_env.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Local Chat Completions providers use unauthenticated loopback HTTP",
                    ));
                }
                None
            };
            OpenAiCompatible::for_preset(preset, endpoint, key.as_deref())
                .map(Self::OpenAiCompatible)
        };
        match kind {
            ProviderKind::Ollama => {
                if api_key_env.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "The Ollama provider uses local unauthenticated HTTP",
                    ));
                }
                Ok(Self::Ollama(Ollama::new(
                    endpoint.unwrap_or("http://127.0.0.1:11434"),
                )?))
            }
            ProviderKind::OpenAiCompatible => {
                let endpoint = endpoint.ok_or_else(|| {
                    EngineError::new("invalid_endpoint", "Specify the Chat Completions API base")
                })?;
                if api_key_env.is_some() != api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Specify both the key variable name and its authorized HTTPS origin.",
                    ));
                }
                let token = api_key_env.map(read_key).transpose()?;
                let bearer = api_key_origin
                    .zip(token.as_deref())
                    .map(|(origin, token)| BoundBearer { origin, token });
                Ok(Self::OpenAiCompatible(OpenAiCompatible::new(
                    endpoint, bearer,
                )?))
            }
            ProviderKind::OpenAiChatCompletions => compatible(ChatCompletionsPreset::OpenAi),
            ProviderKind::Azure => {
                let endpoint = endpoint.ok_or_else(|| {
                    EngineError::new(
                        "invalid_endpoint",
                        "Specify the Azure resource origin or /openai/v1 base",
                    )
                })?;
                let Some((key_env, origin)) = api_key_env.zip(api_key_origin) else {
                    return Err(EngineError::new(
                        "invalid_credentials",
                        "Specify the Azure resource key variable and its authorized HTTPS origin",
                    ));
                };
                OpenAiCompatible::for_azure(endpoint, origin, &read_key(key_env)?)
                    .map(Self::OpenAiCompatible)
            }
            ProviderKind::OpenRouter => compatible(ChatCompletionsPreset::OpenRouter),
            ProviderKind::DeepSeek => compatible(ChatCompletionsPreset::DeepSeek),
            ProviderKind::Xai => compatible(ChatCompletionsPreset::Xai),
            ProviderKind::Groq => compatible(ChatCompletionsPreset::Groq),
            ProviderKind::Mistral => compatible(ChatCompletionsPreset::Mistral),
            ProviderKind::LlamaCpp => compatible(ChatCompletionsPreset::LlamaCpp),
            ProviderKind::LmStudio => compatible(ChatCompletionsPreset::LmStudio),
            ProviderKind::MlxLm => compatible(ChatCompletionsPreset::MlxLm),
            ProviderKind::Anthropic | ProviderKind::Gemini | ProviderKind::OpenAiResponses => {
                if endpoint.is_some() || api_key_origin.is_some() {
                    return Err(EngineError::new(
                        "invalid_endpoint",
                        "This provider's API key is bound to its built-in official origin.",
                    ));
                }
                let key = read_key(api_key_env.ok_or_else(|| {
                    EngineError::new(
                        "invalid_credentials",
                        "Specify the name of the host environment variable holding this provider’s API key.",
                    )
                })?)?;
                match kind {
                    ProviderKind::Anthropic => Anthropic::new(&key).map(Self::Anthropic),
                    ProviderKind::Gemini => Gemini::new(&key).map(Self::Gemini),
                    ProviderKind::OpenAiResponses => {
                        OpenAiResponses::new(&key).map(Self::OpenAiResponses)
                    }
                    _ => unreachable!(),
                }
            }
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
