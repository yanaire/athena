//! Operator-approved, bounded Streamable HTTP MCP transport.

pub(crate) mod schema;

use crate::{cancelled, digest};
use athena_core::EngineError;
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    redirect::Policy,
    Client, Method, Response, Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const PROTOCOL: &str = "2025-06-18";
const TRANSPORT: &str = "streamable-http";
const REQUEST_LIMIT: usize = 256 * 1024;
const RESPONSE_LIMIT: usize = 512 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HttpMcpConfig {
    pub endpoint: String,
    pub tool_names: Vec<String>,
    pub bearer_origin: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpMcpTool {
    pub input_schema: Value,
    pub output_schema: Option<Value>,
    pub schema_sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpMcpPin {
    pub config: HttpMcpConfig,
    pub transport: String,
    pub protocol_version: String,
    pub server_name: String,
    pub server_version: String,
    pub tools: BTreeMap<String, HttpMcpTool>,
}

pub struct HttpMcpOutcome<T> {
    pub result: Result<T, EngineError>,
    pub termination: &'static str,
}

fn error(code: &'static str, message: &str) -> EngineError {
    EngineError::new(code, message)
}

fn protocol() -> EngineError {
    error(
        "mcp_protocol",
        "The endpoint did not return a supported MCP response.",
    )
}

fn expired() -> EngineError {
    error("mcp_timeout", "The MCP operation reached its deadline.")
}

fn bounded_text(value: Option<&Value>, limit: usize) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control))
}

fn tool_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn canonical_digest(mut value: Value) -> String {
    value.sort_all_objects();
    digest(value.to_string().as_bytes())
}

impl HttpMcpConfig {
    pub fn normalized(mut self) -> Result<Self, EngineError> {
        let invalid = || {
            error("mcp_invalid_endpoint", "Use an explicit loopback HTTP or HTTPS endpoint without embedded credentials, a query, or a fragment.")
        };
        if self.endpoint.len() > 2048 {
            return Err(invalid());
        }
        let url = Url::parse(&self.endpoint).map_err(|_| invalid())?;
        let local = loopback(&url);
        if url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.scheme() == "https" || url.scheme() == "http" && local)
        {
            return Err(invalid());
        }
        if let Some(origin) = &self.bearer_origin {
            if local || url.scheme() != "https" || origin != &url.origin().ascii_serialization() {
                return Err(error(
                    "mcp_credential_origin",
                    "Bearer authentication requires the exact non-loopback HTTPS origin.",
                ));
            }
        }
        if self.tool_names.is_empty()
            || self.tool_names.len() > 16
            || self.tool_names.iter().any(|name| !tool_name(name))
        {
            return Err(error(
                "mcp_tool_selection",
                "Choose one to sixteen exact MCP tool names.",
            ));
        }
        self.tool_names.sort();
        if self.tool_names.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(error(
                "mcp_tool_selection",
                "MCP tool names must be distinct.",
            ));
        }
        self.endpoint = url.into();
        Ok(self)
    }
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(host)) => host == "localhost",
        None => false,
    }
}

struct Session<'a> {
    config: HttpMcpConfig,
    client: Client,
    bearer: Option<&'a str>,
    session: Option<HeaderValue>,
    next_id: u64,
    pending: Option<u64>,
}

impl<'a> Session<'a> {
    fn new(config: HttpMcpConfig, bearer: Option<&'a str>) -> Result<Self, EngineError> {
        let config = config.normalized()?;
        if config.bearer_origin.is_some() != bearer.is_some()
            || bearer.is_some_and(|value| {
                !(16..=8192).contains(&value.len())
                    || config.endpoint.contains(value)
                    || config.tool_names.iter().any(|tool| tool.contains(value))
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
            })
        {
            return Err(error(
                "mcp_credentials",
                "Provide one explicit bearer token only for the pinned HTTPS origin.",
            ));
        }
        let client = Client::builder()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .resolve("localhost", SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .connect_timeout(Duration::from_secs(4))
            .build()
            .map_err(|_| error("mcp_transport", "Could not initialize the HTTP transport."))?;
        Ok(Self {
            config,
            client,
            bearer,
            session: None,
            next_id: 1,
            pending: None,
        })
    }

    fn headers(&self) -> Result<HeaderMap, EngineError> {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        headers.insert("MCP-Protocol-Version", HeaderValue::from_static(PROTOCOL));
        if let Some(session) = &self.session {
            headers.insert("Mcp-Session-Id", session.clone());
        }
        if let Some(token) = self.bearer {
            let mut value =
                HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| protocol())?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        Ok(headers)
    }

    async fn post(&self, body: &Value) -> Result<Response, EngineError> {
        let body = serde_json::to_vec(body).map_err(|_| protocol())?;
        if body.len() > REQUEST_LIMIT {
            return Err(error(
                "mcp_request_limit",
                "The MCP request exceeds its byte limit.",
            ));
        }
        self.client
            .post(&self.config.endpoint)
            .headers(self.headers()?)
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|_| error("mcp_transport", "The MCP connection failed."))
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, EngineError> {
        let id = self.next_id;
        self.next_id += 1;
        self.pending = Some(id);
        let response = self
            .post(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        if !response.status().is_success() {
            return Err(error(
                "mcp_http_error",
                "The MCP endpoint rejected the request.",
            ));
        }
        let mut sessions = response.headers().get_all("Mcp-Session-Id").iter();
        if let Some(header) = sessions.next() {
            if sessions.next().is_some() {
                return Err(protocol());
            }
            if method == "initialize" {
                let token = header
                    .to_str()
                    .ok()
                    .filter(|token| {
                        (1..=256).contains(&token.len())
                            && token.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
                    })
                    .ok_or_else(protocol)?;
                if self.bearer.is_some_and(|bearer| token.contains(bearer)) {
                    return Err(protocol());
                }
                let mut header = header.clone();
                header.set_sensitive(true);
                self.session = Some(header);
            } else if self.session.as_ref() != Some(header) {
                return Err(protocol());
            }
        }
        let result = response_value(response, id, self.bearer).await;
        self.pending = None;
        result
    }

    async fn discovery(&mut self) -> Result<HttpMcpPin, EngineError> {
        let initialized = self.request("initialize", json!({"protocolVersion":PROTOCOL,"clientInfo":{"name":"Athena Native","version":"0.1.0"},"capabilities":{}})).await?;
        if initialized["protocolVersion"] != PROTOCOL
            || !initialized["capabilities"]["tools"].is_object()
        {
            return Err(error(
                "mcp_incompatible",
                "The endpoint did not negotiate the pinned MCP version and tools capability.",
            ));
        }
        let name = bounded_text(initialized["serverInfo"].get("name"), 256).ok_or_else(protocol)?;
        let version =
            bounded_text(initialized["serverInfo"].get("version"), 256).ok_or_else(protocol)?;
        let ready = self
            .post(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        if ready.status().as_u16() != 202 {
            return Err(protocol());
        }
        let mut tools = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut cursors = BTreeSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..8 {
            let params = cursor.map_or_else(|| json!({}), |cursor| json!({"cursor":cursor}));
            let page = self.request("tools/list", params).await?;
            let items = page["tools"]
                .as_array()
                .filter(|items| items.len() + seen.len() <= 64)
                .ok_or_else(protocol)?;
            for item in items {
                let name = bounded_text(item.get("name"), 128)
                    .filter(|name| tool_name(name))
                    .ok_or_else(protocol)?;
                if !seen.insert(name.to_owned()) {
                    return Err(protocol());
                }
                if self
                    .config
                    .tool_names
                    .iter()
                    .any(|selected| selected == name)
                {
                    let input_schema = item["inputSchema"].clone();
                    schema::validate(&input_schema)?;
                    let output_schema = item.get("outputSchema").cloned();
                    if let Some(output) = &output_schema {
                        schema::validate(output)?;
                    }
                    let schema_sha256 = canonical_digest(
                        json!({"inputSchema":input_schema,"outputSchema":output_schema}),
                    );
                    tools.insert(
                        name.into(),
                        HttpMcpTool {
                            input_schema,
                            output_schema,
                            schema_sha256,
                        },
                    );
                }
            }
            cursor = match page.get("nextCursor") {
                None => {
                    if tools.len() != self.config.tool_names.len() {
                        return Err(error(
                            "mcp_tool_selection",
                            "An approved tool was absent from the discovered list.",
                        ));
                    }
                    return Ok(HttpMcpPin {
                        config: self.config.clone(),
                        transport: TRANSPORT.into(),
                        protocol_version: PROTOCOL.into(),
                        server_name: name.into(),
                        server_version: version.into(),
                        tools,
                    });
                }
                Some(value) => {
                    let cursor = bounded_text(Some(value), 2048)
                        .ok_or_else(protocol)?
                        .to_owned();
                    if !cursors.insert(cursor.clone()) {
                        return Err(protocol());
                    }
                    Some(cursor)
                }
            };
        }
        Err(protocol())
    }

    async fn close(&self, notify: bool) -> &'static str {
        if let Some(id) = self.pending.filter(|_| notify && self.next_id > 2) {
            let message = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id,"reason":"The operator cancelled the request or its deadline elapsed."}});
            let _ = tokio::time::timeout(Duration::from_millis(250), self.post(&message)).await;
        }
        if self.session.is_none() {
            return "stateless";
        }
        let Ok(headers) = self.headers() else {
            return "failed";
        };
        let deletion = self
            .client
            .request(Method::DELETE, &self.config.endpoint)
            .headers(headers)
            .send();
        match tokio::time::timeout(Duration::from_millis(500), deletion).await {
            Ok(Ok(response)) if response.status().is_success() => "terminated",
            Ok(Ok(response)) if response.status().as_u16() == 405 => "unsupported",
            _ => "failed",
        }
    }
}

fn parse_message(bytes: &[u8], id: u64, token: Option<&str>) -> Result<Option<Value>, EngineError> {
    let response: Value = serde_json::from_slice(bytes).map_err(|_| protocol())?;
    if token.is_some_and(|token| response.to_string().contains(token)) {
        return Err(error(
            "mcp_credential_echo",
            "The endpoint returned data containing an authentication secret.",
        ));
    }
    if response["jsonrpc"] != "2.0" {
        return Err(protocol());
    }
    if let Some(method) = response.get("method") {
        if response.get("id").is_none()
            && method
                .as_str()
                .is_some_and(|s| s.starts_with("notifications/"))
        {
            return Ok(None);
        }
        return Err(protocol());
    }
    if response["id"] != id || response.get("error").is_some() == response.get("result").is_some() {
        return Err(protocol());
    }
    if response.get("error").is_some() {
        return Err(error(
            "mcp_remote_error",
            "The MCP endpoint rejected the RPC request.",
        ));
    }
    response
        .get("result")
        .filter(|value| value.is_object())
        .cloned()
        .map(Some)
        .ok_or_else(protocol)
}

async fn response_value(
    mut response: Response,
    id: u64,
    token: Option<&str>,
) -> Result<Value, EngineError> {
    let event_stream = match response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
    {
        Some(value) if value.eq_ignore_ascii_case("application/json") => false,
        Some(value) if value.eq_ignore_ascii_case("text/event-stream") => true,
        _ => return Err(protocol()),
    };
    let oversized = || {
        error(
            "mcp_response_limit",
            "The MCP response exceeded its byte limit.",
        )
    };
    if response
        .content_length()
        .is_some_and(|len| len > RESPONSE_LIMIT as u64)
    {
        return Err(oversized());
    }
    let mut bytes = Vec::new();
    let mut event = Vec::new();
    let mut consumed = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| error("mcp_transport", "The MCP response ended unexpectedly."))?
    {
        consumed += chunk.len();
        if consumed > RESPONSE_LIMIT {
            return Err(oversized());
        }
        bytes.extend_from_slice(&chunk);
        if !event_stream {
            continue;
        }
        let mut start = 0;
        while let Some(end) = bytes[start..].iter().position(|byte| *byte == b'\n') {
            let line = &bytes[start..start + end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            start += end + 1;
            if line.is_empty() && !event.is_empty() {
                if let Some(result) = parse_message(&event, id, token)? {
                    return Ok(result);
                }
                event.clear();
            } else if let Some(data) = line.strip_prefix(b"data:") {
                event.extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                event.push(b'\n');
            }
        }
        bytes.drain(..start);
    }
    if event_stream {
        return Err(protocol());
    }
    parse_message(&bytes, id, token)?.ok_or_else(protocol)
}

pub async fn discover(
    config: HttpMcpConfig,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<HttpMcpPin> {
    let mut session = match Session::new(config, token) {
        Ok(session) => session,
        Err(error) => {
            return HttpMcpOutcome {
                result: Err(error),
                termination: "not_started",
            }
        }
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        result = tokio::time::timeout(duration, session.discovery()) => result.unwrap_or_else(|_| Err(expired())),
    };
    let termination = session
        .close(
            result
                .as_ref()
                .is_err_and(|err| matches!(err.code, "cancelled" | "mcp_timeout")),
        )
        .await;
    HttpMcpOutcome {
        result,
        termination,
    }
}

pub async fn invoke(
    pin: &HttpMcpPin,
    tool: &str,
    arguments: &Value,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
    before_dispatch: impl FnOnce() -> Result<(), EngineError>,
) -> HttpMcpOutcome<Value> {
    let mut session = match Session::new(pin.config.clone(), token) {
        Ok(session) => session,
        Err(error) => {
            return HttpMcpOutcome {
                result: Err(error),
                termination: "not_started",
            }
        }
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        result = tokio::time::timeout(duration, async {
            let expected = pin.tools.get(tool).ok_or_else(|| error("mcp_tool_selection", "The tool is absent from the approved registration."))?;
            if arguments.to_string().len() > REQUEST_LIMIT - 2048 || !schema::matches(&expected.input_schema, arguments)? {
                return Err(error("mcp_invalid_arguments", "Tool arguments do not match the approved schema."));
            }
            if session.discovery().await? != *pin {
                return Err(error("mcp_pin_changed", "Server identity or tool schemas changed. Register the current configuration explicitly before calling."));
            }
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            before_dispatch()?;
            let result = session.request("tools/call", json!({"name":tool,"arguments":arguments})).await?;
            let items = result["content"].as_array().filter(|items| items.len() <= 128 && items.iter().all(|item| item["type"] == "text" && item["text"].is_string())).ok_or_else(protocol)?;
            if result.get("isError").is_some_and(|value| !value.is_boolean()) || result.get("structuredContent").is_some_and(|value| !value.is_object()) {
                return Err(protocol());
            }
            if result["isError"] == true {
                return Err(error("mcp_tool_failed", "The MCP tool reported failure."));
            }
            if let Some(output) = &expected.output_schema {
                if !schema::matches(output, &result["structuredContent"])? {
                    return Err(error("mcp_invalid_result", "The MCP result does not match the approved output schema."));
                }
            }
            let mut safe = json!({"content":items.iter().map(|item| json!({"type":"text","text":item["text"]})).collect::<Vec<_>>()});
            if let Some(structured) = result.get("structuredContent") {
                safe["structuredContent"] = structured.clone();
            }
            Ok(safe)
        }) => result.unwrap_or_else(|_| Err(expired())),
    };
    let termination = session
        .close(
            result
                .as_ref()
                .is_err_and(|err| matches!(err.code, "cancelled" | "mcp_timeout")),
        )
        .await;
    HttpMcpOutcome {
        result,
        termination,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_secret_echoes_or_reverse_requests() {
        let token = "synthetic-credential-only";
        let echoed = json!({"jsonrpc":"2.0","id":1,"result":{"message":token}});
        assert_eq!(
            parse_message(echoed.to_string().as_bytes(), 1, Some(token))
                .unwrap_err()
                .code,
            "mcp_credential_echo"
        );
        let reverse = br#"{"jsonrpc":"2.0","id":42,"method":"sampling/createMessage"}"#;
        assert_eq!(
            parse_message(reverse, 1, None).unwrap_err().code,
            "mcp_protocol"
        );
        let explicit_error = br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"private remote details"}}"#;
        let error = parse_message(explicit_error, 1, None).unwrap_err();
        assert_eq!(error.code, "mcp_remote_error");
        assert!(!error.message.contains("private remote details"));
    }

    #[test]
    fn rejects_reference_and_executable_schema_features() {
        for raw in [
            json!({"type":"object","properties":{"file":{"$ref":"https://example.invalid/schema"}}}),
            json!({"type":"object","properties":{"name":{"type":"string","pattern":".*"}}}),
        ] {
            assert_eq!(
                schema::validate(&raw).unwrap_err().code,
                "mcp_unsupported_schema"
            );
        }
    }
}
