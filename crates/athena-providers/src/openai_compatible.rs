use std::{net::IpAddr, time::Duration};

use async_trait::async_trait;
use athena_core::{EngineError, Message, ModelDelta, ModelRequest, Provider, Role, TurnEnd};
use reqwest::{header, Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{sse::ChatStream, ModelCapabilities};

const MAX_REQUEST: usize = 2 << 20;
const MAX_METADATA: usize = 2 << 20;

/// An explicitly configured Chat Completions endpoint. URL settings are trusted
/// operator input. It never follows redirects or consults system proxy settings.
pub struct OpenAiCompatible {
    base: Url,
    http: Client,
    authorization: Option<header::HeaderValue>,
}

pub struct BoundBearer<'a> {
    pub origin: &'a str,
    pub token: &'a str,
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
                cost_tracking: false,
                model_context_window: None,
            },
        }
    }
}

#[derive(Deserialize)]
struct Models {
    data: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

fn transport(error: reqwest::Error) -> EngineError {
    if error.is_timeout() {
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

impl OpenAiCompatible {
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
            } else if !host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
            {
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
        let authorization = bearer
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
                let token = bearer.token;
                let invalid = || EngineError::new("invalid_credentials", "Invalid bearer token");
                if token.is_empty()
                    || token.len() > 8192
                    || !token.bytes().all(|byte| byte.is_ascii_graphic())
                {
                    return Err(invalid());
                }
                let mut value = header::HeaderValue::from_str(&format!("Bearer {token}"))
                    .map_err(|_| invalid())?;
                value.set_sensitive(true);
                Ok(value)
            })
            .transpose()?;
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(transport)?;
        Ok(Self {
            base,
            http,
            authorization,
        })
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, EngineError> {
        let url = self
            .base
            .join(path)
            .map_err(|_| EngineError::new("invalid_endpoint", "Invalid API base"))?;
        let mut request = self.http.request(method, url);
        if let Some(authorization) = &self.authorization {
            request = request.header(header::AUTHORIZATION, authorization.clone());
        }
        Ok(request)
    }

    async fn send(request: RequestBuilder) -> Result<Response, EngineError> {
        let response = crate::retry::send(request).await.map_err(transport)?;
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(status_error(response.status()))
        }
    }

    pub async fn models(&self) -> Result<Vec<String>, EngineError> {
        let mut response = Self::send(self.request(Method::GET, "models")?).await?;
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
        let models: Models = serde_json::from_slice(&bytes)
            .map_err(|_| EngineError::new("provider_protocol", "Invalid model list"))?;
        let mut names: Vec<_> = models
            .data
            .into_iter()
            .map(|model| model.id)
            .filter(|name| validate_model(name).is_ok())
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    pub fn capabilities(&self, model: &str) -> Result<CompatibleCapabilities, EngineError> {
        validate_model(model)?;
        Ok(CompatibleCapabilities::text_tools(model))
    }
}

fn wire_message(message: &Message) -> Result<Value, EngineError> {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };
    let mut value = json!({"role":role, "content":message.content});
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
                json!({
                    "id":call.id, "type":"function",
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
        value["tool_call_id"] = json!(id);
    }
    Ok(value)
}

#[async_trait]
impl Provider for OpenAiCompatible {
    fn id(&self) -> &str {
        "openai-compatible"
    }

    async fn stream(
        &self,
        request: &ModelRequest,
        emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
    ) -> Result<TurnEnd, EngineError> {
        validate_model(&request.model)?;
        let messages: Vec<_> = request
            .messages
            .iter()
            .map(wire_message)
            .collect::<Result<_, _>>()?;
        let mut body = json!({
            "model":request.model,
            "messages":messages,
            "stream":true,
            "stream_options":{"include_usage":true}
        });
        if !request.tools.is_empty() {
            body["tools"] = request.tools.iter().map(|tool| json!({
                "type":"function",
                "function":{"name":tool.name,"description":tool.description,"parameters":tool.parameters}
            })).collect::<Vec<_>>().into();
        }
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| EngineError::new("provider_request", "Invalid chat request"))?;
        if bytes.len() > MAX_REQUEST {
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
        let mut stream = ChatStream::default();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if stream.push(&chunk, emit)? {
                break;
            }
        }
        stream.finish()
    }
}
