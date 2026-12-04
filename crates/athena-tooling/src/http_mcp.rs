//! Operator-approved, bounded Streamable HTTP MCP transport.

pub(crate) mod schema;

use crate::{
    cancelled, digest,
    mcp::content::{bounded_text, Request, MAX_ITEMS},
};
use athena_core::{
    network::{detect_unsupported_proxy_auth, invalid_extra_ca, read_extra_ca_cert, NetworkPolicy},
    EngineError,
};
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, PROXY_AUTHENTICATE},
    redirect::Policy,
    Certificate, Client, Method, Proxy, Response, StatusCode, Url,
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
const MAX_PAGES: usize = 8;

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

pub(super) fn schema_changed() -> EngineError {
    error(
        "mcp_schema_changed",
        "The pinned MCP endpoint, server identity, or tool schemas changed. Approve the current configuration explicitly.",
    )
}

fn tool_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

pub(super) fn tool_schema_sha256(input: &Value, output: Option<&Value>) -> String {
    let mut value = json!({"inputSchema":input,"outputSchema":output});
    value.sort_all_objects();
    digest(value.to_string().as_bytes())
}

impl HttpMcpConfig {
    pub fn is_unauthenticated_loopback_http(&self) -> bool {
        self.bearer_origin.is_none()
            && Url::parse(&self.endpoint).is_ok_and(|url| url.scheme() == "http" && loopback(&url))
    }

    pub fn normalized(mut self) -> Result<Self, EngineError> {
        let invalid = || {
            error("mcp_invalid_endpoint", "Use an explicit loopback HTTP or HTTPS endpoint without embedded credentials, a query, or a fragment.")
        };
        if self.endpoint.len() > 2048
            || self
                .endpoint
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
            || self.endpoint.split_once("://").is_none_or(|(_, rest)| {
                rest.split('/')
                    .next()
                    .is_some_and(|authority| authority.is_empty() || authority.contains('@'))
            })
        {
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
        if self.tool_names.len() > 16 || self.tool_names.iter().any(|name| !tool_name(name)) {
            return Err(error(
                "mcp_tool_selection",
                "Choose at most sixteen exact MCP tool names.",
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

impl HttpMcpPin {
    /// Validate the stored pin without contacting the server.
    pub fn validate(&self) -> Result<(), EngineError> {
        check_pin(self, &self.config.clone().normalized()?)
    }

    /// Validate the stored pin and the exact arguments without contacting the server.
    pub fn validate_arguments(&self, tool: &str, arguments: &Value) -> Result<(), EngineError> {
        self.validate()?;
        self.checked_tool(tool, arguments).map(|_| ())
    }

    fn checked_tool(&self, tool: &str, arguments: &Value) -> Result<&HttpMcpTool, EngineError> {
        let expected = self.tools.get(tool).ok_or_else(|| {
            error(
                "mcp_tool_selection",
                "The tool is absent from the approved registration.",
            )
        })?;
        if arguments.to_string().len() > REQUEST_LIMIT - 2048
            || !schema::matches(&expected.input_schema, arguments)?
        {
            return Err(error(
                "mcp_invalid_arguments",
                "Tool arguments do not match the approved schema.",
            ));
        }
        Ok(expected)
    }
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
        }
        Some(url::Host::Domain(host)) => matches!(host, "localhost" | "localhost."),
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
        let policy = NetworkPolicy::from_env()?;
        let mut builder = Client::builder()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .resolve("localhost", SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .resolve("localhost.", SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .connect_timeout(Duration::from_secs(4));
        for (scheme, proxy_cfg) in [
            ("http", policy.http_proxy()),
            ("https", policy.https_proxy()),
        ] {
            let Some(proxy_cfg) = proxy_cfg else {
                continue;
            };
            let address = proxy_cfg.address().clone();
            let scoped = policy.clone();
            let mut proxy = Proxy::custom(move |target| {
                (target.scheme() == scheme && scoped.proxy_for(target).is_some())
                    .then(|| address.clone())
            });
            if let Some((user, password)) = proxy_cfg.basic_auth() {
                proxy = proxy.basic_auth(user, password);
            }
            builder = builder.proxy(proxy);
        }
        for path in policy.extra_ca_cert_paths() {
            let data = read_extra_ca_cert(path)?;
            let certs = match Certificate::from_pem_bundle(&data) {
                Ok(list) if !list.is_empty() => list,
                _ => vec![Certificate::from_der(&data).map_err(|_| invalid_extra_ca())?],
            };
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        let client = builder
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
        if self.bearer.is_some_and(|token| {
            body.windows(token.len())
                .any(|bytes| bytes == token.as_bytes())
        }) {
            return Err(error(
                "mcp_credentials",
                "The MCP request contains the bearer token outside its authentication header.",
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
        if response.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            if let Some(unsupported) = response
                .headers()
                .get_all(PROXY_AUTHENTICATE)
                .iter()
                .find_map(|value| {
                    let challenge = String::from_utf8_lossy(value.as_bytes());
                    detect_unsupported_proxy_auth(response.status().as_u16(), &[&challenge])
                })
            {
                return Err(unsupported);
            }
        }
        if response.status().as_u16() == 404 && self.session.is_some() {
            return Err(error(
                "mcp_session_expired",
                "The MCP session is no longer available.",
            ));
        }
        if !response.status().is_success() {
            return Err(error(
                "mcp_http_error",
                "The MCP endpoint rejected the request.",
            ));
        }
        self.check_session_header(&response, method == "initialize")?;
        let result = response_value(response, id, self.bearer).await;
        self.pending = None;
        result
    }

    fn check_session_header(
        &mut self,
        response: &Response,
        initializing: bool,
    ) -> Result<(), EngineError> {
        let mut sessions = response.headers().get_all("Mcp-Session-Id").iter();
        if let Some(header) = sessions.next() {
            if sessions.next().is_some() {
                return Err(protocol());
            }
            if initializing {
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
        Ok(())
    }

    async fn discovery(
        &mut self,
        capability: Option<&str>,
        expected: Option<&HttpMcpPin>,
    ) -> Result<HttpMcpPin, EngineError> {
        let initialized = self.request("initialize", json!({"protocolVersion":PROTOCOL,"clientInfo":{"name":"Athena Native","version":"0.1.0"},"capabilities":{}})).await?;
        if initialized["protocolVersion"] != PROTOCOL
            || !initialized["capabilities"].is_object()
            || !self.config.tool_names.is_empty()
                && !initialized["capabilities"]["tools"].is_object()
        {
            return Err(error(
                "mcp_incompatible",
                "The endpoint did not negotiate the pinned MCP version and requested capabilities.",
            ));
        }
        let name = bounded_text(initialized["serverInfo"].get("name"), 256).ok_or_else(protocol)?;
        let version =
            bounded_text(initialized["serverInfo"].get("version"), 256).ok_or_else(protocol)?;
        if expected.is_some_and(|pin| name != pin.server_name || version != pin.server_version) {
            return Err(schema_changed());
        }
        if capability.is_some_and(|key| !initialized["capabilities"][key].is_object()) {
            return Err(error(
                "mcp_capability_unavailable",
                "The MCP endpoint does not advertise the requested capability.",
            ));
        }
        let ready = self
            .post(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        if ready.status().as_u16() != 202 || ready.content_length().is_some_and(|len| len != 0) {
            return Err(protocol());
        }
        self.check_session_header(&ready, false)?;
        let tools = if self.config.tool_names.is_empty() {
            BTreeMap::new()
        } else {
            self.discover_tools().await?
        };
        Ok(HttpMcpPin {
            config: self.config.clone(),
            transport: TRANSPORT.into(),
            protocol_version: PROTOCOL.into(),
            server_name: name.into(),
            server_version: version.into(),
            tools,
        })
    }

    async fn discover_tools(&mut self) -> Result<BTreeMap<String, HttpMcpTool>, EngineError> {
        let mut tools = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut cursors = BTreeSet::new();
        let mut params = json!({});
        for _ in 0..MAX_PAGES {
            let page = self.request("tools/list", params).await?;
            let items = page["tools"]
                .as_array()
                .filter(|items| items.len() + seen.len() <= MAX_ITEMS)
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
                    let schema_sha256 = tool_schema_sha256(&input_schema, output_schema.as_ref());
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
            params = match next_page(&page, &mut cursors)? {
                None => {
                    if tools.len() != self.config.tool_names.len() {
                        return Err(error(
                            "mcp_tool_selection",
                            "An approved tool was absent from the discovered list.",
                        ));
                    }
                    return Ok(tools);
                }
                Some(params) => params,
            };
        }
        Err(protocol())
    }

    async fn content_list(
        &mut self,
        request: Request<'_>,
        method: &str,
        mut params: Value,
    ) -> Result<Value, EngineError> {
        let (field, key) = request.list_key().ok_or_else(protocol)?;
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cursors = BTreeSet::new();
        let mut bytes = 0;
        for _ in 0..MAX_PAGES {
            let page = request.validate(self.request(method, params).await?)?;
            for entry in page[field].as_array().ok_or_else(protocol)? {
                bytes += entry.to_string().len();
                if entries.len() >= MAX_ITEMS
                    || bytes > RESPONSE_LIMIT
                    || !seen.insert(entry[key].to_string())
                {
                    return Err(protocol());
                }
                entries.push(entry.clone());
            }
            match next_page(&page, &mut cursors)? {
                Some(next) => params = next,
                None => return Ok(json!({field:entries})),
            }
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
            Ok(Ok(response))
                if response.status().is_success() || response.status().as_u16() == 404 =>
            {
                "terminated"
            }
            Ok(Ok(response)) if response.status().as_u16() == 405 => "unsupported",
            _ => "failed",
        }
    }
}

fn next_page(page: &Value, cursors: &mut BTreeSet<String>) -> Result<Option<Value>, EngineError> {
    page.get("nextCursor")
        .map(|cursor| {
            let cursor = bounded_text(Some(cursor), 2048).ok_or_else(protocol)?;
            if !cursors.insert(cursor.to_owned()) {
                return Err(protocol());
            }
            Ok(json!({"cursor":cursor}))
        })
        .transpose()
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
    let mut first_line = true;
    let mut after_cr = false;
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
        if !event_stream {
            bytes.extend_from_slice(&chunk);
            continue;
        }
        for byte in chunk {
            if std::mem::take(&mut after_cr) && byte == b'\n' {
                continue;
            }
            if !matches!(byte, b'\r' | b'\n') {
                bytes.push(byte);
                continue;
            }
            after_cr = byte == b'\r';
            let line = if std::mem::take(&mut first_line) {
                bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)
            } else {
                &bytes
            };
            if line.is_empty() {
                if !event.is_empty() && event != b"\n" {
                    if let Some(result) = parse_message(&event, id, token)? {
                        return Ok(result);
                    }
                }
                event.clear();
            } else if line == b"data" {
                event.push(b'\n');
            } else if let Some(data) = line.strip_prefix(b"data:") {
                event.extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                event.push(b'\n');
            }
            bytes.clear();
        }
    }
    if event_stream {
        return Err(protocol());
    }
    parse_message(&bytes, id, token)?.ok_or_else(protocol)
}

async fn with_session<'a, T>(
    config: HttpMcpConfig,
    token: Option<&'a str>,
    duration: Duration,
    cancel: &CancellationToken,
    operation: impl AsyncFnOnce(&mut Session<'a>) -> Result<T, EngineError>,
) -> HttpMcpOutcome<T> {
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
        result = tokio::time::timeout(duration, operation(&mut session)) => result.unwrap_or_else(|_| Err(expired())),
    };
    close_session(&session, result).await
}

async fn close_session<T>(
    session: &Session<'_>,
    result: Result<T, EngineError>,
) -> HttpMcpOutcome<T> {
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

pub async fn discover(
    config: HttpMcpConfig,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<HttpMcpPin> {
    with_session(config, token, duration, cancel, async |session| {
        session.discovery(None, None).await
    })
    .await
}

fn check_pin(pin: &HttpMcpPin, config: &HttpMcpConfig) -> Result<(), EngineError> {
    if pin.config != *config
        || pin.transport != TRANSPORT
        || pin.protocol_version != PROTOCOL
        || !pin.tools.keys().eq(pin.config.tool_names.iter())
        || pin.tools.values().any(|tool| {
            tool.schema_sha256
                != tool_schema_sha256(&tool.input_schema, tool.output_schema.as_ref())
                || schema::validate(&tool.input_schema).is_err()
                || tool
                    .output_schema
                    .as_ref()
                    .is_some_and(|output| schema::validate(output).is_err())
        })
    {
        return Err(schema_changed());
    }
    Ok(())
}

async fn refresh_pin(
    session: &mut Session<'_>,
    pin: &HttpMcpPin,
    capability: Option<&str>,
) -> Result<HttpMcpPin, EngineError> {
    session
        .discovery(capability, Some(pin))
        .await
        .map_err(|error| {
            if matches!(
                error.code,
                "mcp_incompatible" | "mcp_unsupported_schema" | "mcp_tool_selection"
            ) {
                schema_changed()
            } else {
                error
            }
        })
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
    invoke_tool(pin, (tool, arguments), token, duration, cancel, before_dispatch, || {
        error("mcp_pin_changed", "The tool input schema changed. Register the current configuration explicitly before calling.")
    }).await
}

/// Invoke one pinned tool, rejecting any schema drift before dispatch.
pub async fn call_tool(
    pin: &HttpMcpPin,
    tool: &str,
    arguments: &Value,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
    before_dispatch: impl FnOnce() -> Result<(), EngineError>,
) -> HttpMcpOutcome<Value> {
    invoke_tool(
        pin,
        (tool, arguments),
        token,
        duration,
        cancel,
        before_dispatch,
        schema_changed,
    )
    .await
}

async fn invoke_tool(
    pin: &HttpMcpPin,
    (tool, arguments): (&str, &Value),
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
    before_dispatch: impl FnOnce() -> Result<(), EngineError>,
    input_schema_changed: fn() -> EngineError,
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
            check_pin(pin, &session.config)?;
            let expected = pin.checked_tool(tool, arguments)?;
            if token.is_some_and(|token| arguments.to_string().contains(token)) {
                return Err(error(
                    "mcp_credentials",
                    "The MCP arguments contain the bearer token.",
                ));
            }

            let current = refresh_pin(&mut session, pin, None).await?;
            if current
                .tools
                .iter()
                .any(|(name, tool)| tool.output_schema != pin.tools[name].output_schema)
            {
                return Err(schema_changed());
            }
            if current != *pin {
                return Err(input_schema_changed());
            }
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            before_dispatch()?;
            let result = session
                .request("tools/call", json!({"name":tool,"arguments":arguments}))
                .await?;
            tool_result(&result, expected.output_schema.as_ref())
        }) => result.unwrap_or_else(|_| Err(expired())),
    };
    close_session(&session, result).await
}

fn tool_result(result: &Value, output_schema: Option<&Value>) -> Result<Value, EngineError> {
    let items = result["content"]
        .as_array()
        .filter(|items| {
            items.len() <= 128
                && items
                    .iter()
                    .all(|item| item["type"] == "text" && item["text"].is_string())
        })
        .ok_or_else(protocol)?;
    if result
        .get("isError")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err(protocol());
    }
    if result["isError"] == true {
        return Err(error("mcp_tool_failed", "The MCP tool reported failure."));
    }
    if let Some(output) = output_schema {
        if !schema::matches(output, &result["structuredContent"])? {
            return Err(error(
                "mcp_invalid_result",
                "The MCP result does not match the approved output schema.",
            ));
        }
    }
    let mut safe = json!({"content":items.iter().map(|item| json!({"type":"text","text":item["text"]})).collect::<Vec<_>>()});
    if let Some(structured) = result.get("structuredContent") {
        if !structured.is_object() {
            return Err(protocol());
        }
        safe["structuredContent"] = structured.clone();
    }
    Ok(safe)
}

async fn content_operation(
    pin: &HttpMcpPin,
    request: Request<'_>,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<Value> {
    with_session(
        pin.config.clone(),
        token,
        duration,
        cancel,
        async |session| {
            check_pin(pin, &session.config)?;
            let (method, params) = request.rpc()?;
            if params.to_string().len() > REQUEST_LIMIT - 128 {
                return Err(error(
                    "mcp_request_limit",
                    "The MCP request exceeds its byte limit.",
                ));
            }
            if refresh_pin(session, pin, Some(request.capability())).await? != *pin {
                return Err(schema_changed());
            }
            if request.list_key().is_some() {
                session.content_list(request, method, params).await
            } else {
                request.validate(session.request(method, params).await?)
            }
        },
    )
    .await
}

/// List resources from the exact approved endpoint, subject to the catalog limits.
pub async fn list_resources(
    pin: &HttpMcpPin,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<Value> {
    content_operation(pin, Request::ListResources, token, duration, cancel).await
}

/// Read the URI through the approved MCP endpoint without dereferencing it locally.
pub async fn read_resource(
    pin: &HttpMcpPin,
    uri: &str,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<Value> {
    content_operation(pin, Request::ReadResource(uri), token, duration, cancel).await
}

/// List prompts from the exact approved endpoint, subject to the catalog limits.
pub async fn list_prompts(
    pin: &HttpMcpPin,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<Value> {
    content_operation(pin, Request::ListPrompts, token, duration, cancel).await
}

/// Retrieve a prompt from the approved endpoint with an object of string arguments.
pub async fn get_prompt(
    pin: &HttpMcpPin,
    name: &str,
    arguments: &Value,
    token: Option<&str>,
    duration: Duration,
    cancel: &CancellationToken,
) -> HttpMcpOutcome<Value> {
    content_operation(
        pin,
        Request::GetPrompt(name, arguments),
        token,
        duration,
        cancel,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    mod fixture;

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
