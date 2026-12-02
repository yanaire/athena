use std::net::IpAddr;

use async_trait::async_trait;
use athena_core::{
    EngineError, ImagePart, Message, ModelDelta, ModelRequest, Provider, ProviderRunState, Role,
    TurnEnd,
};
use reqwest::{header, Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    image::{self, ImageRequest},
    network, reasoning,
    secret::{self, Output},
    sse::ChatStream,
    ModelCapabilities, ReasoningEffort,
};

const MAX_REQUEST: usize = 2 << 20;
const MAX_METADATA: usize = 2 << 20;

/// An explicitly configured Chat Completions endpoint. URL settings are trusted
/// operator input. Redirects are disabled and proxy use follows the launcher policy.
#[derive(Clone)]
pub struct OpenAiCompatible {
    base: Url,
    http: Client,
    credential: Option<(header::HeaderName, header::HeaderValue)>,
    selection: Selection,
    pub(crate) reasoning: Option<(String, ReasoningEffort)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Generic,
    Preset(ChatCompletionsPreset),
    Azure,
}

pub struct BoundBearer<'a> {
    pub origin: &'a str,
    pub token: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatCompletionsPreset {
    OpenAi,
    OpenRouter,
    DeepSeek,
    Xai,
    Groq,
    Mistral,
    LlamaCpp,
    LmStudio,
    MlxLm,
}

impl ChatCompletionsPreset {
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenAi => "openai-chat-completions",
            Self::OpenRouter => "openrouter",
            Self::DeepSeek => "deepseek",
            Self::Xai => "xai",
            Self::Groq => "groq",
            Self::Mistral => "mistral",
            Self::LlamaCpp => "llama-cpp",
            Self::LmStudio => "lm-studio",
            Self::MlxLm => "mlx-lm",
        }
    }

    pub fn official_base(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("https://api.openai.com/v1/"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1/"),
            Self::DeepSeek => Some("https://api.deepseek.com/"),
            Self::Xai => Some("https://api.x.ai/v1/"),
            Self::Groq => Some("https://api.groq.com/openai/v1/"),
            Self::Mistral => Some("https://api.mistral.ai/v1/"),
            Self::LlamaCpp | Self::LmStudio | Self::MlxLm => None,
        }
    }
}

/// Features implemented on the wire. The API's model list does not attest that
/// a particular model accepts these features or returns usage.
#[derive(Debug, Serialize)]
pub struct CompatibleCapabilities {
    pub model_capabilities_verified: bool,
    #[serde(flatten)]
    pub adapter: ModelCapabilities,
}

impl CompatibleCapabilities {
    pub(crate) fn text_tools(model: &str) -> Self {
        Self {
            model_capabilities_verified: false,
            adapter: ModelCapabilities {
                model: model.into(),
                streaming: true,
                tools: true,
                system_messages: true,
                multi_turn: true,
                token_usage: true,
                structured_output: false,
                image_input: false,
                reasoning_effort: false,
                reasoning_efforts: vec![],
                cost_tracking: false,
                model_context_window: None,
            },
        }
    }

    pub(crate) fn attest_tools(&mut self, tools: bool) {
        self.model_capabilities_verified = true;
        self.adapter.tools = tools;
    }

    pub(crate) fn attest_image_input(&mut self) {
        if !self.model_capabilities_verified {
            self.attest_tools(false);
        }
        self.adapter.image_input = true;
    }
}

#[derive(Deserialize)]
struct Models {
    data: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    capabilities: Option<Value>,
    supported_parameters: Option<Value>,
    reasoning: Option<Value>,
    context_length: Option<Value>,
    max_context_length: Option<Value>,
}

fn transport(error: reqwest::Error) -> EngineError {
    if let Some(error) = network::proxy_transport_error(&error) {
        error
    } else if error.is_timeout() {
        EngineError::new("provider_timeout", "Chat Completions request timed out")
    } else {
        EngineError::new("provider_connection", "Chat Completions connection failed")
    }
}

fn status_error(status: StatusCode) -> EngineError {
    let (code, message) = match status {
        StatusCode::TOO_MANY_REQUESTS => ("provider_rate_limit", "Chat Completions rate limit"),
        StatusCode::NOT_FOUND => (
            "provider_not_found",
            "Chat Completions model or endpoint not found",
        ),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            ("provider_auth", "Chat Completions refused authorization")
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => {
            ("provider_timeout", "Chat Completions request timed out")
        }
        status if status.is_server_error() => (
            "provider_unavailable",
            "Chat Completions server unavailable",
        ),
        _ => ("provider_rejected", "Chat Completions rejected the request"),
    };
    EngineError::new(code, message)
}

fn validate_model(model: &str) -> Result<(), EngineError> {
    if model.is_empty()
        || model.len() > 256
        || model.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(EngineError::new("invalid_model", "Invalid model name"));
    }
    Ok(())
}

fn azure_resource_host(input: &str, allow_api_base: bool) -> Option<String> {
    // Check raw URL components before any normalization of escapes or dot segments.
    let input = input.strip_prefix("https://")?;
    let (authority, path) = input.split_once('/').unwrap_or((input, ""));
    if !(path.is_empty() || allow_api_base && matches!(path, "openai/v1" | "openai/v1/")) {
        return None;
    }
    if authority.len() > 63 + ".services.ai.azure.com".len() + ":443".len() {
        return None;
    }
    let host = authority
        .strip_suffix(":443")
        .unwrap_or(authority)
        .to_ascii_lowercase();
    let resource = host
        .strip_suffix(".openai.azure.com")
        .or_else(|| host.strip_suffix(".services.ai.azure.com"))?;
    if !(2..=63).contains(&resource.len())
        || !resource.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !resource.ends_with(|c: char| c.is_ascii_alphanumeric())
        || !resource
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return None;
    }
    Some(host)
}

fn credential_value(
    token: &str,
    prefix: &str,
    message: &'static str,
) -> Result<header::HeaderValue, EngineError> {
    let invalid = || EngineError::new("invalid_credentials", message);
    if token.is_empty() || token.len() > 8192 || !token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(invalid());
    }
    let mut value =
        header::HeaderValue::from_str(&format!("{prefix}{token}")).map_err(|_| invalid())?;
    value.set_sensitive(true);
    Ok(value)
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

impl OpenAiCompatible {
    pub(crate) fn endpoint(&self) -> &str {
        self.base.as_str()
    }

    pub fn new(base_url: &str, bearer: Option<BoundBearer<'_>>) -> Result<Self, EngineError> {
        let invalid = || {
            EngineError::new(
                "invalid_endpoint",
                "Expected an explicit HTTPS or loopback HTTP API base without credentials, query, or fragment",
            )
        };
        let mut base = Url::parse(base_url).map_err(|_| invalid())?;
        if !matches!(base.scheme(), "http" | "https")
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(invalid());
        }
        if base.scheme() == "http" {
            let host = base.host_str().ok_or_else(invalid)?;
            if host == "localhost" {
                base.set_host(Some("127.0.0.1")).map_err(|_| invalid())?;
            } else if !is_loopback(host) {
                return Err(invalid());
            }
            if bearer.is_some() {
                return Err(EngineError::new(
                    "invalid_credentials",
                    "Bearer credentials require HTTPS",
                ));
            }
        }
        // Treat the explicit path as a directory when resolving the API routes.
        if !base.path().ends_with('/') {
            base.path_segments_mut().map_err(|_| invalid())?.push("");
        }
        let credential = bearer
            .map(|bearer| {
                let origin = Url::parse(bearer.origin).map_err(|_| invalid())?;
                if origin.scheme() != "https"
                    || !origin.username().is_empty()
                    || origin.password().is_some()
                    || origin.path() != "/"
                    || origin.query().is_some()
                    || origin.fragment().is_some()
                    || origin.origin() != base.origin()
                {
                    return Err(EngineError::new(
                        "credential_origin_mismatch",
                        "The bearer credential must be explicitly bound to this HTTPS origin.",
                    ));
                }
                credential_value(bearer.token, "Bearer ", "Invalid bearer token")
                    .map(|value| (header::AUTHORIZATION, value))
            })
            .transpose()?;
        let http = crate::vendor::client_builder()?
            .build()
            .map_err(transport)?;
        Ok(Self {
            base,
            http,
            credential,
            selection: Selection::Generic,
            reasoning: None,
        })
    }

    /// An Azure v1 key is scoped to one explicitly approved public-cloud resource.
    pub fn for_azure(endpoint: &str, key_origin: &str, api_key: &str) -> Result<Self, EngineError> {
        let host = azure_resource_host(endpoint, true).ok_or_else(|| {
            EngineError::new(
                "invalid_endpoint",
                "Expected a public Azure resource HTTPS origin or its /openai/v1 API base",
            )
        })?;
        if azure_resource_host(key_origin, false).as_deref() != Some(host.as_str()) {
            return Err(EngineError::new(
                "credential_origin_mismatch",
                "The Azure API key must be bound to this exact HTTPS resource origin",
            ));
        }
        let key = credential_value(api_key, "", "Invalid Azure API key")?;
        let mut provider = Self::new(&format!("https://{host}/openai/v1/"), None)?;
        provider.credential = Some((header::HeaderName::from_static("api-key"), key));
        provider.selection = Selection::Azure;
        Ok(provider)
    }

    /// Hosted presets require a bearer for a fixed official HTTPS origin. Local
    /// presets require an explicit unauthenticated loopback HTTP API base.
    pub fn for_preset(
        preset: ChatCompletionsPreset,
        endpoint: Option<&str>,
        token: Option<&str>,
    ) -> Result<Self, EngineError> {
        let mut provider = if let Some(base) = preset.official_base() {
            if endpoint.is_some() {
                return Err(EngineError::new(
                    "invalid_endpoint",
                    "This provider uses its fixed official HTTPS API base",
                ));
            }
            let token = token.ok_or_else(|| {
                EngineError::new(
                    "invalid_credentials",
                    "This provider requires an explicit API key",
                )
            })?;
            let origin = Url::parse(base)
                .map_err(|_| EngineError::new("invalid_endpoint", "Invalid official API base"))?
                .origin()
                .ascii_serialization();
            Self::new(
                base,
                Some(BoundBearer {
                    origin: &origin,
                    token,
                }),
            )?
        } else {
            if token.is_some() {
                return Err(EngineError::new(
                    "invalid_credentials",
                    "Local Chat Completions presets use unauthenticated loopback HTTP",
                ));
            }
            let invalid = || {
                EngineError::new(
                    "invalid_endpoint",
                    "Specify the loopback HTTP Chat Completions API base with --endpoint",
                )
            };
            let endpoint = endpoint.ok_or_else(invalid)?;
            let url = Url::parse(endpoint).map_err(|_| invalid())?;
            if url.scheme() != "http" || !url.host_str().is_some_and(is_loopback) {
                return Err(invalid());
            }
            Self::new(endpoint, None)?
        };
        provider.selection = Selection::Preset(preset);
        Ok(provider)
    }

    fn token(&self) -> Option<&str> {
        self.credential
            .as_ref()
            .and_then(|(_, value)| secret::token(value))
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, EngineError> {
        let url = self
            .base
            .join(path)
            .map_err(|_| EngineError::new("invalid_endpoint", "Invalid API base"))?;
        if url.origin() != self.base.origin() {
            return Err(EngineError::new(
                "invalid_endpoint",
                "Provider URL escaped its origin.",
            ));
        }
        let mut request = self.http.request(method, url);
        if let Some((name, value)) = &self.credential {
            request = request.header(name, value.clone());
        }
        Ok(request)
    }

    async fn send(request: RequestBuilder) -> Result<Response, EngineError> {
        let response = crate::retry::send(request).await.map_err(transport)?;
        if let Some(error) = network::proxy_response_error(&response) {
            Err(error)
        } else if response.status().is_success() {
            Ok(response)
        } else {
            Err(status_error(response.status()))
        }
    }

    async fn metadata<T: serde::de::DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<T, EngineError> {
        let mut response = Self::send(request).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_METADATA {
                return Err(EngineError::new(
                    "provider_limit",
                    "Model list exceeded byte limit",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| EngineError::new("provider_protocol", "Invalid model metadata"))
    }

    async fn catalog(&self) -> Result<Vec<Model>, EngineError> {
        let models: Models = self.metadata(self.request(Method::GET, "models")?).await?;
        let mut names: Vec<_> = models
            .data
            .into_iter()
            .filter(|model| {
                self.selection != Selection::Preset(ChatCompletionsPreset::Mistral)
                    || model
                        .capabilities
                        .as_ref()
                        .and_then(|caps| caps["completion_chat"].as_bool())
                        == Some(true)
            })
            .filter(|entry| {
                validate_model(&entry.id).is_ok() && !secret::contains(&entry.id, self.token())
            })
            .collect();
        names.sort_by(|a, b| a.id.cmp(&b.id));
        names.dedup_by(|a, b| a.id == b.id);
        Ok(names)
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        Ok(self
            .catalog()
            .await?
            .into_iter()
            .map(|entry| entry.id)
            .collect())
    }

    pub(crate) async fn discover_models(
        &self,
    ) -> Result<Vec<(String, CompatibleCapabilities)>, EngineError> {
        let catalog = self.catalog().await?;
        let lm_studio = self.lm_studio_catalog().await?;
        let mut models = Vec::with_capacity(catalog.len());
        for entry in catalog {
            if self.validate_model_argument(&entry.id).is_err() {
                continue;
            }
            let mut caps = self.catalog_capabilities(&entry)?;
            self.enrich_loopback(&entry.id, &lm_studio, &mut caps)
                .await?;
            models.push((entry.id, caps));
        }
        Ok(models)
    }

    pub(crate) async fn negotiated_capabilities(
        &self,
        model: &str,
    ) -> Result<CompatibleCapabilities, EngineError> {
        let mut caps = self.capabilities(model)?;
        if matches!(
            self.selection,
            Selection::Preset(
                ChatCompletionsPreset::Mistral
                    | ChatCompletionsPreset::OpenRouter
                    | ChatCompletionsPreset::Xai
            )
        ) {
            if let Some(entry) = self
                .catalog()
                .await?
                .into_iter()
                .find(|entry| entry.id == model)
            {
                caps = self.catalog_capabilities(&entry)?;
            }
        }
        let lm_studio = self.lm_studio_catalog().await?;
        self.enrich_loopback(model, &lm_studio, &mut caps).await?;
        Ok(caps)
    }

    fn catalog_capabilities(&self, entry: &Model) -> Result<CompatibleCapabilities, EngineError> {
        use ChatCompletionsPreset::*;
        let mut caps = self.capabilities(&entry.id)?;
        match self.selection {
            Selection::Preset(Mistral) => {
                caps.adapter.model_context_window = entry
                    .max_context_length
                    .as_ref()
                    .and_then(Value::as_u64)
                    .filter(|limit| *limit > 0);
                if let Some(tools) = entry
                    .capabilities
                    .as_ref()
                    .and_then(|info| info["function_calling"].as_bool())
                {
                    // Mistral thinking blocks stay private and cannot yet be replayed to tool turns.
                    caps.attest_tools(tools && caps.adapter.reasoning_efforts.is_empty());
                }
            }
            Selection::Preset(OpenRouter) => {
                // https://openrouter.ai/docs/guides/overview/models
                caps.adapter.model_context_window = entry
                    .context_length
                    .as_ref()
                    .and_then(Value::as_u64)
                    .filter(|limit| *limit > 0);
                if let Some(parameters) = entry
                    .supported_parameters
                    .as_ref()
                    .and_then(Value::as_array)
                {
                    let supported = |key: &str| parameters.iter().any(|parameter| parameter == key);
                    if supported("reasoning") {
                        if let Some(info) = &entry.reasoning {
                            caps.adapter
                                .set_reasoning_efforts(reasoning::reported_levels(
                                    &info["supported_efforts"],
                                ));
                        }
                    }
                    // Reasoning-enabled upstreams may require replaying private reasoning details.
                    caps.attest_tools(
                        supported("tools")
                            && !supported("reasoning")
                            && !supported("reasoning_effort"),
                    );
                }
            }
            Selection::Preset(Xai) => {
                caps.adapter.model_context_window = entry
                    .context_length
                    .as_ref()
                    .and_then(Value::as_u64)
                    .filter(|limit| *limit > 0);
                if let Some(capabilities) = &entry.capabilities {
                    let mut efforts = reasoning::reported_levels(&capabilities["reasoning_effort"]);
                    // Gate catalog values to levels and IDs documented for Chat Completions.
                    efforts.retain(|effort| caps.adapter.reasoning_efforts.contains(effort));
                    if capabilities["reasoning_effort"].is_array() {
                        caps.adapter.set_reasoning_efforts(efforts);
                    }
                }
            }
            _ => {}
        }
        Ok(caps)
    }

    async fn optional_metadata(&self, request: RequestBuilder) -> Result<Value, EngineError> {
        match self.metadata(request).await {
            Err(error) if matches!(error.code, "provider_not_found" | "provider_rejected") => {
                Ok(Value::Null)
            }
            result => result,
        }
    }

    async fn lm_studio_catalog(&self) -> Result<Value, EngineError> {
        if self.selection != Selection::Preset(ChatCompletionsPreset::LmStudio) {
            return Ok(Value::Null);
        }
        self.optional_metadata(self.request(Method::GET, "../api/v1/models")?)
            .await
    }

    async fn enrich_loopback(
        &self,
        model: &str,
        lm_studio: &Value,
        caps: &mut CompatibleCapabilities,
    ) -> Result<(), EngineError> {
        use ChatCompletionsPreset::*;
        match self.selection {
            Selection::Preset(LlamaCpp) => {
                // https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md
                let props = self
                    .optional_metadata(
                        self.request(Method::GET, "../props")?
                            .query(&[("model", model), ("autoload", "false")]),
                    )
                    .await?;
                let template = &props["chat_template_caps"];
                if let Some((tools, calls)) = template["supports_tools"]
                    .as_bool()
                    .zip(template["supports_tool_calls"].as_bool())
                {
                    caps.attest_tools(tools && calls);
                }
                caps.adapter.model_context_window = props["default_generation_settings"]["n_ctx"]
                    .as_u64()
                    .filter(|limit| *limit > 0);
                caps.adapter
                    .set_reasoning_efforts(reasoning::reported_levels(
                        &template["reasoning_effort_levels"],
                    ));
            }
            Selection::Preset(LmStudio) => {
                // https://lmstudio.ai/docs/developer/rest/list
                if let Some(entry) = lm_studio["models"].as_array().and_then(|models| {
                    models.iter().find(|entry| {
                        entry["type"] == "llm"
                            && (entry["key"] == model
                                || entry["loaded_instances"]
                                    .as_array()
                                    .is_some_and(|instances| {
                                        instances.iter().any(|instance| instance["id"] == model)
                                    }))
                    })
                }) {
                    caps.adapter.model_context_window = entry["max_context_length"]
                        .as_u64()
                        .filter(|limit| *limit > 0);
                    if let Some(tools) = entry["capabilities"]["trained_for_tool_use"].as_bool() {
                        caps.attest_tools(tools);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn capabilities(&self, model: &str) -> Result<CompatibleCapabilities, EngineError> {
        self.validate_model_argument(model)?;
        let mut caps = CompatibleCapabilities::text_tools(model);
        if self.selection == Selection::Preset(ChatCompletionsPreset::OpenAi) {
            reasoning::openai_capabilities(&mut caps, model, false);
            return Ok(caps);
        }
        use ChatCompletionsPreset::*;
        use ReasoningEffort::*;
        if self.selection == Selection::Preset(Mistral) && crate::mistral::image_input(model) {
            caps.attest_image_input();
        }
        let (efforts, tools, context): (&[ReasoningEffort], bool, Option<u64>) =
            match (self.selection, model) {
                // https://api-docs.deepseek.com/api/create-chat-completion
                (Selection::Preset(DeepSeek), "deepseek-flash" | "deepseek-v4-pro") => {
                    (&[Off, Low, High, Max], false, Some(1_000_000))
                }
                // https://console.groq.com/docs/reasoning
                (Selection::Preset(Groq), "openai/gpt-oss-20b" | "openai/gpt-oss-120b") => {
                    (&[Low, Medium, High], true, Some(131_072))
                }
                (Selection::Preset(Groq), "qwen/qwen3.8-27b") => {
                    (&[Off, Low, Medium, High], true, None)
                }
                (Selection::Preset(Groq), "meta-models/muse-spark-open") => {
                    (&[Low, Medium, High, Xhigh], true, None)
                }
                (Selection::Preset(Groq), "llama-3.3-70b-versatile" | "llama-3.1-8b-instant") => {
                    (&[], true, Some(131_072))
                }
                // https://docs.x.ai/developers/model-capabilities/text/reasoning
                (Selection::Preset(Xai), "grok-4.7" | "grok-4.6") => {
                    (&[Low, Medium, High, Xhigh], false, None)
                }
                (Selection::Preset(Xai), "grok-4.5") => (&[Low, Medium, High], false, None),
                (Selection::Preset(Xai), "grok-4.3") => (&[Off, Low, Medium], false, None),
                // https://docs.mistral.ai/inference/conversations/reasoning
                (Selection::Preset(Mistral), "mistral-large-4" | "mistral-large-4-0") => {
                    (&[Low, Medium, High], false, None)
                }
                (Selection::Preset(Mistral), "mistral-medium-3-5" | "mistral-small-2603") => {
                    (&[Off, High], false, None)
                }
                (Selection::Preset(Mistral), "zai-glm-5-3" | "zai-glm-5-3-flash") => {
                    (&[Low, High, Max], false, None)
                }
                _ => return Ok(caps),
            };
        caps.attest_tools(tools);
        caps.adapter.set_reasoning_efforts(efforts.to_vec());
        caps.adapter.model_context_window = context;
        Ok(caps)
    }

    fn validate_model_argument(&self, model: &str) -> Result<(), EngineError> {
        secret::check(model, self.token())?;
        if self.selection != Selection::Azure {
            return validate_model(model);
        }
        if !(1..=64).contains(&model.len())
            || !model.bytes().any(|c| c.is_ascii_alphanumeric())
            || !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(EngineError::new(
                "invalid_model",
                "Expected a bounded Azure deployment name using ASCII letters, digits, hyphens, underscores, or periods",
            ));
        }
        Ok(())
    }
}

fn wire_message(
    message: &Message,
    images: &[ImagePart],
    mut mistral_ids: Option<&mut crate::mistral::ToolIds>,
) -> Result<Value, EngineError> {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };
    let mut value = json!({"role":role, "content":message.content});
    if !images.is_empty() {
        let mut parts = Vec::new();
        if !message.content.is_empty() {
            parts.push(json!({"type":"text", "text":message.content}));
        }
        parts.extend(images.iter().map(|image| {
            let url = image.to_data_url();
            let url = if mistral_ids.is_some() {
                json!(url)
            } else {
                json!({"url":url})
            };
            json!({"type":"image_url", "image_url":url})
        }));
        value["content"] = parts.into();
    }
    if !message.tool_calls.is_empty() {
        if message.role != Role::Assistant {
            return Err(EngineError::new(
                "provider_request",
                "Only assistant messages can issue tool calls",
            ));
        }
        value["tool_calls"] = message
            .tool_calls
            .iter()
            .map(|call| {
                let id = match &mut mistral_ids {
                    Some(ids) => ids.wire_id(&call.id),
                    None => call.id.clone(),
                };
                json!({
                    "id":id, "type":"function",
                    "function":{"name":call.name, "arguments":call.arguments.to_string()}
                })
            })
            .collect::<Vec<_>>()
            .into();
    }
    if message.role == Role::Tool {
        let id = message
            .tool_call_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                EngineError::new("provider_request", "Tool result is missing its call ID")
            })?;
        if let Some(ids) = mistral_ids {
            value["tool_call_id"] = json!(ids.wire_id(id));
            if let Some(name) = &message.tool_name {
                value["name"] = json!(name);
            }
        } else {
            value["tool_call_id"] = json!(id);
        }
    }
    Ok(value)
}

#[async_trait]
impl Provider for OpenAiCompatible {
    fn id(&self) -> &str {
        match self.selection {
            Selection::Generic => "openai-compatible",
            Selection::Preset(preset) => preset.id(),
            Selection::Azure => "azure",
        }
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.stream_with_images(request, &[], emit).await
    }

    async fn stream_with_images_in_run(
        &self,
        request: &ModelRequest,
        images: &[ImagePart],
        _state: &mut ProviderRunState,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        self.validate_model_argument(&request.model)?;
        let request = ImageRequest::new(request, images)?;
        if !images.is_empty() && !self.capabilities(&request.model)?.adapter.image_input {
            return Err(image::unsupported());
        }
        let preset = match self.selection {
            Selection::Preset(preset) => Some(preset),
            _ => None,
        };
        let mut mistral_ids = (preset == Some(ChatCompletionsPreset::Mistral))
            .then(|| crate::mistral::ToolIds::for_history(&request.messages));
        let messages: Vec<_> = request
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| {
                wire_message(message, request.parts(index), mistral_ids.as_mut())
            })
            .collect::<Result<_, _>>()?;
        let mut body = json!({
            "model":request.model,
            "messages":messages,
            "stream":true
        });
        if !matches!(
            preset,
            Some(ChatCompletionsPreset::Groq | ChatCompletionsPreset::Mistral)
        ) {
            body["stream_options"] = json!({"include_usage":true});
        }
        let effort = reasoning::for_model(&self.reasoning, &request.model);
        if preset == Some(ChatCompletionsPreset::DeepSeek) {
            body["thinking"] = json!({"type": if effort.is_some_and(|e| e != ReasoningEffort::Off) {
                "enabled"
            } else {
                "disabled"
            }});
        }
        if let Some(effort) = effort {
            if !request.tools.is_empty()
                && matches!(
                    preset,
                    Some(
                        ChatCompletionsPreset::DeepSeek
                            | ChatCompletionsPreset::Mistral
                            | ChatCompletionsPreset::OpenRouter
                            | ChatCompletionsPreset::Xai
                    )
                )
                && effort != ReasoningEffort::Off
            {
                return Err(EngineError::new(
                    "unsupported_capability",
                    "This adapter cannot continue tool calls at the selected reasoning level.",
                ));
            }
            if preset == Some(ChatCompletionsPreset::OpenRouter) {
                body["reasoning"] = json!({"effort":effort.openai(),"exclude":true});
            } else {
                body["reasoning_effort"] = json!(effort.openai());
            }
        }
        if preset == Some(ChatCompletionsPreset::OpenRouter)
            && (effort.is_some() || !request.tools.is_empty())
        {
            body["provider"] = json!({"require_parameters":true});
        }
        if !request.tools.is_empty() {
            body["tools"] = request.tools.iter().map(|tool| json!({
                "type":"function",
                "function":{"name":tool.name,"description":tool.description,"parameters":tool.parameters}
            })).collect::<Vec<_>>().into();
        }
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| EngineError::new("provider_request", "Invalid chat request"))?;
        if bytes.len() > image::request_byte_limit(images, MAX_REQUEST) {
            return Err(EngineError::new(
                "provider_limit",
                "Chat request exceeded byte limit",
            ));
        }
        let mut response = Self::send(
            self.request(Method::POST, "chat/completions")?
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "text/event-stream")
                .body(bytes),
        )
        .await?;
        let event_stream = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"));
        if !event_stream {
            return Err(EngineError::new(
                "provider_protocol",
                "Expected a Chat Completions event stream",
            ));
        }
        let mut stream = ChatStream::new(preset);
        let mut output = Output::new(self.token(), images);
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if stream.push(&chunk, &mut |ModelDelta::Text(fragment)| {
                output.text(fragment, emit)
            })? {
                break;
            }
        }
        let turn = stream.finish()?;
        output.finish(&turn, emit)?;
        Ok(turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_fixture::{event, fixture, history, model, response};
    use std::io::Write;

    #[tokio::test]
    async fn verified_openai_sends_image_parts_and_rejects_split_reflection() {
        let images = [
            crate::vendor_fixture::image(),
            crate::vendor_fixture::image(),
        ];
        let payload = images[0].base64_data();
        let interior = &payload[35..];
        assert!(interior.len() >= 63);
        let stream = ["A caption. ", &interior[..47], &interior[47..]]
            .into_iter()
            .map(|text| event(json!({"choices":[{"index":0,"delta":{"content":text}}]})))
            .collect::<String>();
        let (origin, server) = fixture(vec![response("200 OK", "text/event-stream", stream)]);
        let mut provider = OpenAiCompatible::new(&origin, None).unwrap();
        assert!(!provider.capabilities("gpt-4o").unwrap().adapter.image_input);
        provider.selection = Selection::Preset(ChatCompletionsPreset::OpenAi);
        assert!(provider.capabilities("gpt-4o").unwrap().adapter.image_input);
        assert!(
            !provider
                .capabilities("gpt-3.5-turbo")
                .unwrap()
                .adapter
                .image_input
        );
        let error = provider
            .stream_with_images(&model("gpt-4o-unknown"), &images, &mut |_| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.code, "unsupported_capability");
        assert_eq!(
            error.message,
            "The selected model is not verified for image input."
        );
        let error = provider
            .stream_with_images(
                &model("gpt-4o"),
                &[images[0].clone(), images[0].clone(), images[0].clone()],
                &mut |_| Ok(()),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "too_many_images");
        let mut request = model("gpt-4o");
        request
            .messages
            .push(Message::text(Role::User, "Describe it."));
        let mut seen = String::new();
        let result = provider
            .stream_with_images(&request, &images, &mut |ModelDelta::Text(text)| {
                seen.push_str(&text);
                Ok(())
            })
            .await;
        let error = result.unwrap_err();
        assert_eq!(error.code, "provider_protocol");
        assert_eq!(seen, "A caption. ");
        assert!(!format!("{error:?} {images:?}").contains(payload));
        let requests = server.join().unwrap();
        let messages = &requests[0].body["messages"];
        assert_eq!(messages[1]["content"], "What is twice two?");
        let image = json!({"type":"image_url","image_url":{"url":images[0].to_data_url()}});
        assert_eq!(
            messages[2]["content"],
            json!([{"type":"text","text":"Describe it."}, image, image])
        );
    }

    #[tokio::test]
    async fn profile_catalog_attests_levels_and_authenticated_streams_reject_reflected_credentials()
    {
        const CANARY: &str = "canary-secret-8bb5b0";
        let listing = json!({"data":[
            {"id":CANARY},
            {"id":"reasoning-model","supported_parameters":["reasoning","tools"],"context_length":32768,
                "reasoning":{"supported_efforts":["high","low"]}},
            {"id":"plain","supported_parameters":["tools"]}
        ]}).to_string();
        let chunk = |delta: Value, finish: Option<&str>| {
            event(json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]}))
        };
        let terminal = "data: [DONE]\r\n\r\n";
        let stream = |parts: &[&str]| {
            let mut output = String::new();
            for part in parts {
                output.push_str(&chunk(json!({"content":part}), None));
            }
            output.push_str(&chunk(json!({}), Some("stop")));
            output.push_str(terminal);
            output
        };
        let (origin, server) = fixture(vec![
            response("200 OK", "application/json", listing.clone()),
            response("200 OK", "application/json", listing),
            response("200 OK", "text/event-stream", stream(&["Answer."])),
            response("200 OK", "text/event-stream", stream(&["Safe text. canary-", "secret-8bb5b0"])),
            response("200 OK", "text/event-stream", stream(&["Safe text. canary-<thi", "nk>private</think>secret-8bb5b0"])),
            response("200 OK", "text/event-stream", [
                chunk(json!({"tool_calls":[{"index":0,"id":"call-1","type":"function",
                    "function":{"name":"double","arguments":json!({"value":CANARY}).to_string()}}]}), None),
                chunk(json!({}), Some("tool_calls")),
                terminal.into(),
            ].concat()),
            response("429 Too Many Requests", "application/json", CANARY.into()),
        ]);
        let mut adapter =
            OpenAiCompatible::for_preset(ChatCompletionsPreset::OpenRouter, None, Some(CANARY))
                .unwrap();
        adapter.base = Url::parse(&origin).unwrap();
        let mut provider = crate::ConfiguredProvider::OpenAiCompatible(adapter);
        let catalog = provider.discover_models().await.unwrap();
        assert_eq!(
            catalog
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["plain", "reasoning-model"]
        );
        assert!(catalog[0].1.model_tools_verified());
        assert!(!catalog[1].1.model_tools_verified());
        assert_eq!(catalog[1].1.context_window(), Some(32768));
        assert_eq!(
            catalog[1].1.reasoning_efforts(),
            [ReasoningEffort::Low, ReasoningEffort::High]
        );
        provider
            .configure_reasoning("reasoning-model", Some(ReasoningEffort::High))
            .await
            .unwrap();
        let mut request = model("reasoning-model");
        request.tools.clear();
        let mut output = String::new();
        provider
            .adapter()
            .stream(&request, &mut |ModelDelta::Text(fragment)| {
                output.push_str(&fragment);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(output, "Answer.");
        for request in [&request, &request, &model("plain")] {
            let mut output = String::new();
            let error = provider
                .adapter()
                .stream(request, &mut |ModelDelta::Text(fragment)| {
                    output.push_str(&fragment);
                    Ok(())
                })
                .await
                .unwrap_err();
            assert_eq!(error.code, "provider_protocol");
            assert!(!output.contains(CANARY));
            assert!(!error.message.contains(CANARY));
        }
        let error = provider
            .adapter()
            .stream(&request, &mut |_| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.code, "provider_rate_limit");
        assert!(!error.message.contains(CANARY));
        let requests = server.join().unwrap();
        assert_eq!(requests[0].line, "GET /models HTTP/1.1");
        assert_eq!(
            requests[2].body["reasoning"],
            json!({"effort":"high","exclude":true})
        );
        assert_eq!(requests[2].body["provider"]["require_parameters"], true);
        assert!(requests
            .iter()
            .all(
                |request| request.headers["authorization"] == format!("Bearer {CANARY}")
                    && !request.body.to_string().contains(CANARY)
            ));
    }

    #[tokio::test]
    async fn llama_cpp_discovers_the_model_template_without_autoloading_and_forwards_effort() {
        let properties = json!({
            "chat_template_caps":{"supports_tools":true,"supports_tool_calls":true,
                "reasoning_effort_levels":["low","high"]},
            "default_generation_settings":{"n_ctx":8192}
        });
        let stream = event(
            json!({"choices":[{"index":0,"delta":{"content":"Four."},"finish_reason":"stop"}]}),
        ) + "data: [DONE]\r\n\r\n";
        let (origin, server) = fixture(vec![
            response(
                "200 OK",
                "application/json",
                json!({"data":[{"id":"llama-local"}]}).to_string(),
            ),
            response("200 OK", "application/json", properties.to_string()),
            response("200 OK", "application/json", properties.to_string()),
            response("200 OK", "text/event-stream", stream),
        ]);
        let mut provider = crate::ConfiguredProvider::with_secret(
            crate::ProviderKind::LlamaCpp,
            Some(&format!("{origin}v1/")),
            None,
            None,
        )
        .unwrap();
        let discovered = provider.discover_models().await.unwrap();
        assert_eq!(discovered[0].0, "llama-local");
        assert!(discovered[0].1.model_tools_verified());
        assert_eq!(discovered[0].1.context_window(), Some(8192));
        provider
            .configure_reasoning("llama-local", Some(ReasoningEffort::High))
            .await
            .unwrap();
        let mut output = String::new();
        provider
            .adapter()
            .stream(&model("llama-local"), &mut |ModelDelta::Text(fragment)| {
                output.push_str(&fragment);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(output, "Four.");
        let requests = server.join().unwrap();
        assert_eq!(
            requests[1].line,
            "GET /props?model=llama-local&autoload=false HTTP/1.1"
        );
        assert_eq!(requests[3].body["reasoning_effort"], "high");
    }

    #[test]
    fn azure_configuration_pins_the_header_to_one_resource_origin() {
        for host in [
            "sample-23.openai.azure.com",
            "sample-23.services.ai.azure.com",
        ] {
            let origin = format!("https://{host}");
            for tail in ["", "/", "/openai/v1", "/openai/v1/"] {
                let provider = OpenAiCompatible::for_azure(
                    &format!("https://{}:443{tail}", host.to_ascii_uppercase()),
                    &origin,
                    "synthetic-key",
                )
                .unwrap();
                assert_eq!(provider.id(), "azure");
                for (method, route) in [(Method::GET, "models"), (Method::POST, "chat/completions")]
                {
                    let request = provider.request(method, route).unwrap().build().unwrap();
                    assert_eq!(
                        request.url().as_str(),
                        format!("{origin}/openai/v1/{route}")
                    );
                    assert!(request.url().query().is_none());
                    assert_eq!(request.headers()["api-key"], "synthetic-key");
                    assert!(request.headers()["api-key"].is_sensitive());
                    assert!(!request.headers().contains_key(header::AUTHORIZATION));
                }
            }
        }
        let origin = "https://sample-23.openai.azure.com";
        for endpoint in [
            "http://sample-23.openai.azure.com",
            "https://127.0.0.1/openai/v1",
            "https://openai.azure.com",
            "https://x.openai.azure.com",
            "https://-sample.openai.azure.com",
            "https://sample-.openai.azure.com",
            "https://sample_23.openai.azure.com",
            "https://sample-23.openai.azure.com:8443/openai/v1",
            "https://sample-23.openai.azure.com.evil.invalid/openai/v1",
            "https://sample-23.openai.azure.com./openai/v1",
            "https://sample-23.openai.azure.com@evil.invalid/openai/v1",
            "https://someone@sample-23.openai.azure.com/openai/v1",
            "https://sample-23%2eopenai.azure.com/openai/v1",
            "https://sample-23\\.openai.azure.com/openai/v1",
            "https://sample-23.eastus.openai.azure.com/openai/v1",
            "https://eastus.api.cognitive.microsoft.com/openai/v1",
            "https://sample-23.openai.azure.us/openai/v1",
            "https://sample-23.openai.azure.com/openai/deployments/example",
            "https://sample-23.openai.azure.com/openai/v1?api-version=preview",
            "https://sample-23.openai.azure.com/openai/v1/#key",
            "https://sample-23.openai.azure.com/openai/../openai/v1/",
            "https://sample-23.services.ai.azure.com/api/projects/name/openai/v1/",
        ] {
            let error = OpenAiCompatible::for_azure(endpoint, origin, "synthetic-key")
                .err()
                .unwrap();
            assert_eq!(error.code, "invalid_endpoint", "{endpoint}");
            assert!(!error.message.contains("synthetic-key"));
        }
        for bound in [
            "https://another.openai.azure.com",
            "https://sample-23.services.ai.azure.com",
            "https://sample-23.openai.azure.com/openai/v1",
            "https://sample-23.openai.azure.com:8443",
            "https://key-owner@sample-23.openai.azure.com",
        ] {
            assert_eq!(
                OpenAiCompatible::for_azure(origin, bound, "synthetic-key")
                    .err()
                    .unwrap()
                    .code,
                "credential_origin_mismatch",
            );
        }
        for key in ["", "synthetic-key\r\nHeader: value", "synthetic key"] {
            let error = OpenAiCompatible::for_azure(origin, origin, key)
                .err()
                .unwrap();
            assert_eq!(error.code, "invalid_credentials");
            assert!(!error.message.contains("synthetic"));
        }
    }

    #[tokio::test]
    async fn azure_v1_sends_deployment_in_json_and_correlates_streamed_tools() {
        let deployment = "Study_4.1-Blue";
        let stream = |frames: Vec<Value>| {
            let mut body: String = frames.into_iter().map(event).collect();
            body.push_str("data: [DONE]\r\n\r\n");
            response("200 OK", "text/event-stream", body)
        };
        let annotations = json!({"choices":[],"usage":null,"prompt_filter_results":[{"prompt_index":0,"content_filter_results":{"hate":{"filtered":false}}}]});
        let usage = json!({"choices":[],"usage":{"prompt_tokens":9,"completion_tokens":4}});
        let (loopback, server) = fixture(vec![
            response(
                "200 OK",
                "application/json",
                r#"{"object":"list","data":[{"id":"gpt-4.1-mini","object":"model"}]}"#.into(),
            ),
            stream(vec![
                annotations.clone(),
                json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"type":"function","id":"azure-call","function":{"name":"double","arguments":"{\"value\":"}}]},"finish_reason":null}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"2}"}}]},"finish_reason":"tool_calls"}]}),
                usage.clone(),
            ]),
            stream(vec![
                annotations,
                json!({"choices":[{"index":0,"delta":{"content":"Four."},"finish_reason":"stop"}]}),
                usage,
            ]),
            Box::new(|mut stream| {
                write!(stream, "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:1/unapproved\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }),
            stream(vec![
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"content_filter"}]}),
            ]),
        ]);
        let origin = "https://sample-23.openai.azure.com";
        let mut provider = OpenAiCompatible::for_azure(origin, origin, "synthetic-key").unwrap();
        // Only the test substitutes a transport base. The public constructor rejects loopback.
        provider.base = Url::parse(&format!("{loopback}openai/v1/")).unwrap();
        assert_eq!(provider.models().await.unwrap(), ["gpt-4.1-mini"]);
        for invalid in [
            "..",
            "openai/gpt",
            "name%2Fetc",
            "name?x",
            "name#x",
            "hello world",
            "na\nme",
            "한글",
            &"x".repeat(65),
        ] {
            assert_eq!(
                provider.capabilities(invalid).unwrap_err().code,
                "invalid_model"
            );
            assert_eq!(
                provider
                    .stream(&model(invalid), &mut |_| Ok(()))
                    .await
                    .unwrap_err()
                    .code,
                "invalid_model"
            );
        }
        let mut request = model(deployment);
        let mut text = String::new();
        let first = provider.stream(&request, &mut |_| Ok(())).await.unwrap();
        assert_eq!(first.tool_calls.len(), 1);
        assert_eq!(first.tool_calls[0].arguments, json!({"value":2}));
        history(&mut request, first.tool_calls.into_iter().next().unwrap());
        let second = provider
            .stream(&request, &mut |ModelDelta::Text(delta)| {
                text.push_str(&delta);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(text, "Four.");
        assert_eq!(second.usage.input_tokens, Some(9));
        assert_eq!(second.usage.output_tokens, Some(4));
        assert_eq!(
            provider.models().await.unwrap_err().code,
            "provider_rejected"
        );
        assert_eq!(
            provider
                .stream(&model(deployment), &mut |_| Ok(()))
                .await
                .unwrap_err()
                .code,
            "provider_rejected"
        );
        let requests = server.join().unwrap();
        assert_eq!(requests[0].line, "GET /openai/v1/models HTTP/1.1");
        for request in &requests {
            assert_eq!(request.headers["api-key"], "synthetic-key");
            assert!(!request.headers.contains_key("authorization"));
        }
        for request in [&requests[1], &requests[2], &requests[4]] {
            assert_eq!(request.line, "POST /openai/v1/chat/completions HTTP/1.1");
            assert_eq!(request.body["model"], deployment);
            assert_eq!(request.body["stream_options"]["include_usage"], true);
        }
        assert_eq!(
            requests[2].body["messages"][3]["tool_call_id"],
            "azure-call"
        );
    }

    #[tokio::test]
    async fn hosted_presets_pin_routes_and_stream_their_protocol_over_loopback_fixtures() {
        use ChatCompletionsPreset::{DeepSeek, Groq, OpenAi, OpenRouter, Xai};

        for (preset, id, official_base, prefix, asks_usage) in [
            (
                OpenAi,
                "openai-chat-completions",
                "https://api.openai.com/v1/",
                "/v1",
                true,
            ),
            (
                OpenRouter,
                "openrouter",
                "https://openrouter.ai/api/v1/",
                "/api/v1",
                true,
            ),
            (DeepSeek, "deepseek", "https://api.deepseek.com/", "", true),
            (Xai, "xai", "https://api.x.ai/v1/", "/v1", true),
            (
                Groq,
                "groq",
                "https://api.groq.com/openai/v1/",
                "/openai/v1",
                false,
            ),
        ] {
            let production = OpenAiCompatible::for_preset(preset, None, Some("synthetic")).unwrap();
            assert_eq!(production.id(), id);
            for (method, suffix) in [(Method::GET, "models"), (Method::POST, "chat/completions")] {
                let request = production.request(method, suffix).unwrap().build().unwrap();
                assert_eq!(request.url().as_str(), format!("{official_base}{suffix}"));
                let auth = &request.headers()[header::AUTHORIZATION];
                assert_eq!(auth, "Bearer synthetic");
                assert!(auth.is_sensitive());
            }
            assert!(OpenAiCompatible::for_preset(
                preset,
                Some("https://fixture.invalid/"),
                Some("synthetic")
            )
            .is_err());
            assert!(OpenAiCompatible::for_preset(preset, None, None).is_err());

            let stream = |frames: Vec<Value>| {
                let mut body: String = frames.into_iter().map(event).collect();
                body.push_str("data: [DONE]\r\n\r\n");
                response("200 OK", "text/event-stream", body)
            };
            let usage = json!({"prompt_tokens":12,"completion_tokens":3});
            let tool_finish =
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
            let text_finish =
                json!({"choices":[{"index":0,"delta":{"content":"Four."},"finish_reason":"stop"}]});
            let terminal = |mut frame: Value| {
                if preset == Groq {
                    frame["x_groq"] = json!({"id":"fixture","usage":usage});
                    vec![frame]
                } else {
                    vec![frame, json!({"choices":[],"usage":usage})]
                }
            };
            let call_frames = [
                json!({"choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"private",
                    "tool_calls":[{"index":0,"type":"function","id":"call-1","function":{"name":"double","arguments":"{\"value\":"}}]}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"2}"}}]}}]}),
            ];
            let (loopback, server) = fixture(vec![
                response(
                    "200 OK",
                    "application/json",
                    r#"{"data":[{"id":"fixture/model"}]}"#.into(),
                ),
                stream(
                    call_frames
                        .into_iter()
                        .chain(terminal(tool_finish))
                        .collect(),
                ),
                stream(terminal(text_finish)),
            ]);
            // Inject only a test transport. The public constructor has no hosted URL override.
            let mut provider =
                OpenAiCompatible::new(&format!("{}{prefix}", loopback.trim_end_matches('/')), None)
                    .unwrap();
            provider.selection = Selection::Preset(preset);
            assert_eq!(provider.models().await.unwrap(), ["fixture/model"]);
            let mut request = model("fixture/model");
            let mut public = String::new();
            let mut collect = |ModelDelta::Text(text)| {
                public.push_str(&text);
                Ok(())
            };
            let first = provider.stream(&request, &mut collect).await.unwrap();
            assert_eq!(first.tool_calls.len(), 1);
            let call = first.tool_calls.into_iter().next().unwrap();
            assert_eq!(call.arguments, json!({"value":2}));
            history(&mut request, call);
            let second = provider.stream(&request, &mut collect).await.unwrap();
            assert_eq!(second.usage, first.usage);
            assert_eq!(second.usage.input_tokens, Some(12));
            assert_eq!(second.usage.output_tokens, Some(3));
            assert_eq!(public, "Four.");

            let requests = server.join().unwrap();
            assert_eq!(requests[0].line, format!("GET {prefix}/models HTTP/1.1"));
            for wire in &requests[1..] {
                assert_eq!(
                    wire.line,
                    format!("POST {prefix}/chat/completions HTTP/1.1")
                );
                assert!(!wire.headers.contains_key("authorization"));
                assert_eq!(wire.body["tools"][0]["function"]["name"], "double");
                assert_eq!(
                    wire.body.get("stream_options"),
                    asks_usage.then(|| json!({"include_usage":true})).as_ref()
                );
                assert_eq!(
                    wire.body.get("thinking"),
                    (preset == DeepSeek)
                        .then(|| json!({"type":"disabled"}))
                        .as_ref()
                );
            }
            assert_eq!(requests[2].body["messages"][3]["tool_call_id"], "call-1");
            assert!(!requests[2].body.to_string().contains("private"));
        }
    }
}

#[cfg(test)]
mod mistral_tests;
