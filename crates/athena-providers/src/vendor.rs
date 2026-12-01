use std::time::Duration;

use athena_core::{network::NetworkPolicy, EngineError, ModelDelta};
use reqwest::{header, Client, Response, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{event_stream::EventStream, network};

const MAX_BODY: usize = 2 << 20;

pub(crate) fn client_builder() -> Result<reqwest::ClientBuilder, EngineError> {
    Ok(network::build_client_builder(&NetworkPolicy::from_env()?)?
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(120)))
}

#[derive(Clone)]
pub(crate) struct Vendor {
    name: &'static str,
    base: Url,
    client: Client,
    credential: header::HeaderValue,
}

impl Vendor {
    pub(crate) fn new(
        name: &'static str,
        base: &str,
        header_name: &'static str,
        token: &str,
        protocol: Option<(&'static str, &'static str)>,
    ) -> Result<Self, EngineError> {
        Self::with_credential(name, base, header_name, "", token, protocol)
    }

    pub(crate) fn bearer(name: &'static str, base: &str, key: &str) -> Result<Self, EngineError> {
        Self::with_credential(name, base, "authorization", "Bearer ", key, None)
    }

    fn with_credential(
        name: &'static str,
        base: &str,
        header_name: &'static str,
        prefix: &'static str,
        token: &str,
        protocol: Option<(&'static str, &'static str)>,
    ) -> Result<Self, EngineError> {
        let incorrect = || EngineError::new("invalid_credentials", "Invalid provider API key.");
        if token.is_empty() || token.len() > 8192 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(incorrect());
        }
        let mut value =
            header::HeaderValue::from_str(&format!("{prefix}{token}")).map_err(|_| incorrect())?;
        value.set_sensitive(true);
        let mut headers = header::HeaderMap::new();
        headers.insert(header::HeaderName::from_static(header_name), value.clone());
        if let Some((header, value)) = protocol {
            headers.insert(
                header::HeaderName::from_static(header),
                header::HeaderValue::from_static(value),
            );
        }
        let base = Url::parse(base)
            .map_err(|_| EngineError::new("invalid_endpoint", "Invalid provider endpoint."))?;
        let mut builder = client_builder()?.default_headers(headers);
        if !cfg!(test) {
            builder = builder.https_only(true);
        }
        let client = builder.build().map_err(|error| transport(name, error))?;
        Ok(Self {
            name,
            base,
            client,
            credential: value,
        })
    }

    pub(crate) fn token(&self) -> Option<&str> {
        crate::secret::token(&self.credential)
    }

    fn url(&self, route: &str) -> Result<Url, EngineError> {
        let url = self
            .base
            .join(route)
            .map_err(|_| EngineError::new("invalid_endpoint", "Invalid provider URL."))?;
        if url.origin() != self.base.origin() {
            return Err(EngineError::new(
                "invalid_endpoint",
                "Provider URL escaped its origin.",
            ));
        }
        Ok(url)
    }

    async fn successful(&self, request: reqwest::RequestBuilder) -> Result<Response, EngineError> {
        let response = crate::retry::send(request)
            .await
            .map_err(|error| transport(self.name, error))?;
        if let Some(error) = network::proxy_response_error(&response) {
            return Err(error);
        }
        let status = response.status();
        if !status.is_success() {
            let code = match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => "provider_auth",
                StatusCode::NOT_FOUND => "provider_not_found",
                StatusCode::TOO_MANY_REQUESTS => "provider_rate_limit",
                StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => "provider_timeout",
                status if status.is_server_error() => "provider_unavailable",
                _ => "provider_rejected",
            };
            return Err(EngineError::new(
                code,
                format!("{} request failed with HTTP {status}.", self.name),
            ));
        }
        Ok(response)
    }

    pub(crate) async fn metadata<T: DeserializeOwned>(
        &self,
        route: &str,
    ) -> Result<T, EngineError> {
        let mut response = self.successful(self.client.get(self.url(route)?)).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| transport(self.name, error))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_BODY {
                return Err(EngineError::new(
                    "provider_limit",
                    "Provider model catalog exceeded its byte limit.",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| invalid_stream())
    }

    pub(crate) async fn sse(
        &self,
        route: &str,
        body: &Value,
        images: &[athena_core::ImagePart],
        mut event: impl FnMut(&[u8]) -> Result<bool, EngineError> + Send,
    ) -> Result<(), EngineError> {
        let bytes = serde_json::to_vec(body).map_err(|_| invalid_request())?;
        if bytes.len() > crate::image::request_byte_limit(images, MAX_BODY) {
            return Err(EngineError::new(
                "provider_limit",
                "Provider request exceeded byte limit.",
            ));
        }
        let mut response = self
            .successful(
                self.client
                    .post(self.url(route)?)
                    .header(header::ACCEPT, "text/event-stream")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(bytes),
            )
            .await?;
        if !response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"))
            })
        {
            return Err(invalid_stream());
        }
        let mut frames = EventStream::default();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| transport(self.name, error))?
        {
            if frames.push(&chunk, &mut event)? {
                return Ok(());
            }
        }
        if !frames.at_event_boundary() {
            return Err(invalid_stream());
        }
        Ok(())
    }
}

pub(crate) fn invalid_request() -> EngineError {
    EngineError::new(
        "provider_request",
        "Invalid provider request or tool history.",
    )
}

pub(crate) fn invalid_stream() -> EngineError {
    EngineError::new(
        "provider_protocol",
        "Invalid or incomplete provider event stream.",
    )
}

pub(crate) fn stream_error(code: Option<&str>) -> EngineError {
    let code = match code {
        Some("overloaded_error" | "UNAVAILABLE" | "INTERNAL" | "server_error") => {
            "provider_unavailable"
        }
        Some(
            "rate_limit_error"
            | "rate_limit_exceeded"
            | "insufficient_quota"
            | "RESOURCE_EXHAUSTED",
        ) => "provider_rate_limit",
        Some(
            "authentication_error" | "invalid_api_key" | "PERMISSION_DENIED" | "UNAUTHENTICATED",
        ) => "provider_auth",
        _ => "provider_stream_error",
    };
    EngineError::new(code, "Provider reported an inference error.")
}

pub(crate) fn emit_text(
    value: &Value,
    emit: &mut (dyn FnMut(ModelDelta) -> Result<(), EngineError> + Send),
) -> Result<(), EngineError> {
    let text = value.as_str().ok_or_else(invalid_stream)?;
    if !text.is_empty() {
        emit(ModelDelta::Text(text.into()))?;
    }
    Ok(())
}

fn transport(name: &str, error: reqwest::Error) -> EngineError {
    if let Some(error) = network::proxy_transport_error(&error) {
        error
    } else if error.is_timeout() {
        EngineError::new("provider_timeout", format!("{name} request timed out."))
    } else {
        EngineError::new("provider_connection", format!("{name} connection failed."))
    }
}

pub(crate) fn check_model(model: &str) -> Result<(), EngineError> {
    if model.is_empty()
        || model.len() > 256
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(EngineError::new(
            "invalid_model",
            "Invalid provider model name.",
        ));
    }
    Ok(())
}
