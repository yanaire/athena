use std::{net::IpAddr, time::Duration};

use async_trait::async_trait;
use athena_core::{
    EngineError, ImagePart, Message, ModelDelta, ModelRequest, Provider, ProviderRunState, Role,
    TurnEnd,
};
use reqwest::{header, Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    image::{self, ImageRequest},
    network, reasoning,
    secret::Output,
    stream::ChatStream,
    ReasoningEffort,
};

const MAX_REQUEST: usize = 2 << 20;
const MAX_METADATA: usize = 2 << 20;

#[derive(Debug, Serialize)]
pub struct ModelCapabilities {
    pub model: String,
    pub streaming: bool,
    pub tools: bool,
    pub system_messages: bool,
    pub multi_turn: bool,
    pub token_usage: bool,
    pub structured_output: bool,
    pub image_input: bool,
    pub reasoning_effort: bool,
    pub reasoning_efforts: Vec<ReasoningEffort>,
    pub cost_tracking: bool,
    /// Model maximum reported by the provider. The active server context may be smaller.
    pub model_context_window: Option<u64>,
}

impl ModelCapabilities {
    pub(crate) fn set_reasoning_efforts(&mut self, efforts: Vec<ReasoningEffort>) {
        self.reasoning_effort = !efforts.is_empty();
        self.reasoning_efforts = efforts;
    }
}

#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct Show {
    #[serde(default)]
    capabilities: Vec<String>,
    remote_host: Option<String>,
    remote_model: Option<String>,
    model_info: Option<Value>,
    thinking: Option<Thinking>,
}

#[derive(Deserialize)]
struct Thinking {
    #[serde(default)]
    values: Vec<Value>,
}

fn transport(err: reqwest::Error) -> EngineError {
    if let Some(error) = network::proxy_transport_error(&err) {
        error
    } else if err.is_timeout() {
        EngineError::new("provider_timeout", "Ollama request timed out")
    } else {
        EngineError::new("provider_connection", "Ollama connection failed")
    }
}

fn status_error(status: StatusCode) -> EngineError {
    match status {
        StatusCode::TOO_MANY_REQUESTS => {
            EngineError::new("provider_rate_limit", "Ollama rate limited the request")
        }
        StatusCode::NOT_FOUND => {
            EngineError::new("provider_not_found", "Ollama model or endpoint not found")
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            EngineError::new("provider_auth", "Ollama refused authorization")
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => {
            EngineError::new("provider_timeout", "Ollama request timed out")
        }
        status if status.is_server_error() => {
            EngineError::new("provider_unavailable", "Ollama server unavailable")
        }
        _ => EngineError::new("provider_rejected", "Ollama rejected the request"),
    }
}

fn local_model(model: &str) -> Result<(), EngineError> {
    if model.is_empty()
        || model.len() > 256
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
    {
        return Err(EngineError::new(
            "invalid_model",
            "Invalid Ollama model name",
        ));
    }
    let lower = model.to_ascii_lowercase();
    if lower.ends_with(":cloud") || lower.ends_with("-cloud") {
        return Err(EngineError::new(
            "unsupported_model",
            "This adapter requires a locally served model",
        ));
    }
    Ok(())
}

/// HTTP transport for an explicitly configured, trusted local Ollama daemon.
#[derive(Clone)]
pub struct Ollama {
    base: Url,
    http: Client,
    pub(crate) reasoning: Option<(String, ReasoningEffort)>,
}

impl Ollama {
    /// Validated loopback origin used for scoped local research workers.
    pub fn endpoint(&self) -> &str {
        self.base.as_str()
    }

    pub fn new(base_url: &str) -> Result<Self, EngineError> {
        let invalid = || {
            EngineError::new(
                "invalid_endpoint",
                "Expected a loopback HTTP origin without credentials",
            )
        };
        let mut base = Url::parse(base_url).map_err(|_| invalid())?;
        if base.scheme() != "http"
            || !base.username().is_empty()
            || base.password().is_some()
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(invalid());
        }
        let host = base.host_str().ok_or_else(invalid)?;
        if host == "localhost" {
            // Avoid DNS lookup for the only hostname we permit.
            base.set_host(Some("127.0.0.1")).map_err(|_| invalid())?;
        } else if !host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
        {
            return Err(invalid());
        }
        let http = crate::vendor::client_builder()?
            .build()
            .map_err(transport)?;
        Ok(Self {
            base,
            http,
            reasoning: None,
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut url = self.base.clone();
        url.set_path(path);
        self.http.request(method, url)
    }

    // Retry once only when the server explicitly rejected the request as busy.
    // A network failure or a partially consumed stream is never replayed.
    async fn send(build: impl Fn() -> RequestBuilder) -> Result<Response, EngineError> {
        let mut response = build().send().await.map_err(transport)?;
        if matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            let delay = match response.headers().get(header::RETRY_AFTER) {
                None => Some(Duration::from_millis(250)),
                Some(value) => value
                    .to_str()
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|seconds| *seconds <= 2)
                    .map(Duration::from_secs),
            };
            if let Some(delay) = delay {
                drop(response);
                tokio::time::sleep(delay).await;
                response = build().send().await.map_err(transport)?;
            }
        }
        if let Some(error) = network::proxy_response_error(&response) {
            Err(error)
        } else if response.status().is_success() {
            Ok(response)
        } else {
            Err(status_error(response.status()))
        }
    }

    async fn metadata<T: DeserializeOwned>(mut response: Response) -> Result<T, EngineError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_METADATA {
                return Err(EngineError::new(
                    "provider_limit",
                    "Ollama metadata exceeded byte limit",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| EngineError::new("provider_protocol", "Invalid Ollama metadata"))
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        let response = Self::send(|| self.request(Method::GET, "/api/tags")).await?;
        let tags: Tags = Self::metadata(response).await?;
        Ok(tags
            .models
            .into_iter()
            .map(|tag| tag.name)
            .filter(|name| local_model(name).is_ok())
            .collect())
    }

    pub async fn capabilities(&self, model: &str) -> Result<ModelCapabilities, EngineError> {
        local_model(model)?;
        let response = Self::send(|| {
            self.request(Method::POST, "/api/show")
                .json(&json!({"model":model}))
        })
        .await?;
        let info: Show = Self::metadata(response).await?;
        if [info.remote_model, info.remote_host]
            .iter()
            .flatten()
            .any(|s| !s.is_empty())
        {
            return Err(EngineError::new(
                "unsupported_model",
                "This adapter requires a locally served model",
            ));
        }
        let completion = info.capabilities.iter().any(|s| s == "completion");
        let model_context_window = info.model_info.as_ref().and_then(|info| {
            let architecture = info.get("general.architecture")?.as_str()?;
            info.get(format!("{architecture}.context_length"))?.as_u64()
        });
        let mut caps = ModelCapabilities {
            model: model.to_owned(),
            streaming: completion,
            system_messages: completion,
            multi_turn: completion,
            token_usage: completion,
            tools: completion && info.capabilities.iter().any(|s| s == "tools"),
            structured_output: false,
            image_input: completion && info.capabilities.iter().any(|s| s == "vision"),
            reasoning_effort: false,
            reasoning_efforts: vec![],
            cost_tracking: false,
            model_context_window,
        };
        if completion {
            if let Some(thinking) = info.thinking {
                let efforts: Vec<_> = ReasoningEffort::ALL
                    .into_iter()
                    .filter(|effort| thinking.values.contains(&effort.ollama()))
                    .collect();
                if efforts.iter().any(|effort| *effort != ReasoningEffort::Off) {
                    caps.set_reasoning_efforts(efforts);
                }
            } else if info
                .capabilities
                .iter()
                .any(|capability| capability == "thinking")
                && info
                    .model_info
                    .as_ref()
                    .is_some_and(|model| model["general.architecture"] == "gptoss")
            {
                // Older servers advertise GPT-OSS thinking without listing its supported levels.
                caps.set_reasoning_efforts(vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ]);
            }
        }
        Ok(caps)
    }
}

fn wire_message(message: &Message, images: &[ImagePart]) -> Value {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };
    let mut value = json!({"role":role, "content":message.content});
    if !images.is_empty() {
        value["images"] = json!(images
            .iter()
            .map(|image| image.base64_data())
            .collect::<Vec<_>>());
    }
    if !message.tool_calls.is_empty() {
        value["tool_calls"] = message.tool_calls.iter().enumerate().map(|(index, call)| {
            json!({"id":call.id, "function":{"index":index, "name":call.name, "arguments":call.arguments}})
        }).collect::<Vec<_>>().into();
    }
    if let Some(name) = &message.tool_name {
        value["tool_name"] = json!(name);
    }
    if let Some(id) = &message.tool_call_id {
        value["tool_call_id"] = json!(id);
    }
    value
}

#[async_trait]
impl Provider for Ollama {
    fn id(&self) -> &str {
        "ollama"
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
        let request = ImageRequest::new(request, images)?;
        let has_images = !images.is_empty();
        let caps = self.capabilities(&request.model).await.map_err(|error| {
            if has_images && matches!(error.code, "provider_not_found" | "unsupported_model") {
                image::unsupported()
            } else {
                error
            }
        })?;
        if has_images && !caps.image_input {
            return Err(image::unsupported());
        }
        if !caps.streaming || (!request.tools.is_empty() && !caps.tools) {
            return Err(EngineError::new(
                "unsupported_capability",
                "Model did not advertise the requested Ollama capabilities",
            ));
        }
        let messages: Vec<_> = request
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| wire_message(message, request.parts(index)))
            .collect();
        let mut body = json!({
            "model": request.model,
            "messages": messages,
            "stream": true,
            "truncate": false,
            "shift": false,
            "options": {"num_predict": 2048}
        });
        if let Some(effort) = reasoning::for_model(&self.reasoning, &request.model) {
            if !caps.reasoning_efforts.contains(&effort) {
                return Err(reasoning::unsupported());
            }
            body["think"] = effort.ollama();
        }
        if !request.tools.is_empty() {
            body["tools"] = request.tools.iter().map(|tool| json!({
                "type":"function", "function":{"name":tool.name,"description":tool.description,"parameters":tool.parameters}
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
        // Use a replayable serialized body so a server busy response does not reserialize the conversation.
        let mut response = Self::send(|| {
            self.request(Method::POST, "/api/chat")
                .header(header::CONTENT_TYPE, "application/json")
                .body(bytes.clone())
        })
        .await?;
        let assistant_turn = request
            .messages
            .iter()
            .filter(|message| message.role == Role::Assistant)
            .count();
        let mut stream = ChatStream::new(assistant_turn);
        let mut output = Output::new(None, images);
        let mut text = |ModelDelta::Text(fragment)| output.text(fragment, emit);
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            stream.push(&chunk, &mut text)?;
        }
        let turn = stream.finish(&mut text)?;
        output.finish(&turn, emit)?;
        Ok(turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_fixture::{fixture, image, model, response};

    #[tokio::test]
    async fn requires_exact_show_vision_signal_before_posting_images() {
        let (origin, server) = fixture(vec![
            response(
                "200 OK",
                "application/json",
                json!({"capabilities":["completion","Vision","vision-preview"]}).to_string(),
            ),
            response(
                "200 OK",
                "application/json",
                json!({"capabilities":["completion","vision"]}).to_string(),
            ),
            response(
                "200 OK",
                "application/x-ndjson",
                String::from(
                    "{\"message\":{\"role\":\"assistant\",\"content\":\"Four.\"},\"done\":true}\n",
                ),
            ),
        ]);
        let provider = Ollama::new(&origin).unwrap();
        let image = image();
        let images = std::slice::from_ref(&image);
        let mut request = model("plain");
        request.tools.clear();
        let error = provider
            .stream_with_images(&request, images, &mut |_| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.code, "unsupported_capability");
        request.model = "vision-local".into();
        provider
            .stream_with_images(&request, images, &mut |_| Ok(()))
            .await
            .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests[0].line, "POST /api/show HTTP/1.1");
        assert_eq!(requests[0].body, json!({"model":"plain"}));
        assert_eq!(requests[1].body, json!({"model":"vision-local"}));
        assert_eq!(requests[2].line, "POST /api/chat HTTP/1.1");
        assert_eq!(
            requests[2].body["messages"][0],
            json!({"role":"system","content":"Guide"})
        );
        assert_eq!(
            requests[2].body["messages"][1],
            json!({"role":"user","content":"What is twice two?","images":[image.base64_data()]})
        );
    }
}
