//! Local discovery and diagnostics for the configured Ollama and Chat Completions adapters.
use std::{
    collections::HashMap,
    future::{poll_fn, Future},
    net::IpAddr,
    path::PathBuf,
    pin::pin,
    process::{Child, Command, Stdio},
    task::Poll,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use athena_core::{
    network::NetworkPolicy,
    v040::{CapabilityRef, PermissionGrant},
    EngineError, ModelDelta, Provider,
};
use reqwest::{Client, Response, Url};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::{network, sse, stream, ConfiguredProvider, ProviderKind};

type Result<T> = std::result::Result<T, EngineError>;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
pub enum LocalBackendKind {
    Ollama,
    OpenAiCompatibleLocal,
    MlxServer,
    LlamaCpp,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
pub enum HardwareBackend {
    Cpu,
    AppleSiliconMlx,
    Cuda,
    Rocm,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalModelMetadata {
    pub model_id: String,
    pub backend: LocalBackendKind,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    pub parameter_size: Option<String>,
    pub disk_size_bytes: Option<u64>,
    pub family: Option<String>,
    pub hardware_backend: HardwareBackend,
}

#[derive(Debug, Clone, Copy)]
pub struct LocalNetworkPolicy {
    pub allow_remote_lan: bool,
    pub offline_only: bool,
}

impl Default for LocalNetworkPolicy {
    fn default() -> Self {
        Self {
            allow_remote_lan: false,
            offline_only: true,
        }
    }
}

fn endpoint_error() -> EngineError {
    EngineError::new(
        "invalid_endpoint",
        "Expected an approved local HTTP(S) API base",
    )
}

fn endpoint(input: &str, backend: LocalBackendKind, policy: LocalNetworkPolicy) -> Result<Url> {
    let mut url = Url::parse(input).map_err(|_| endpoint_error())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
        || input.contains(['@', '\\'])
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(endpoint_error());
    }
    if url.host_str() == Some("localhost") {
        url.set_host(Some("127.0.0.1"))
            .map_err(|_| endpoint_error())?;
    }
    let ip: IpAddr = url
        .host_str()
        .ok_or_else(endpoint_error)?
        .trim_matches(['[', ']'])
        .parse()
        .map_err(|_| endpoint_error())?;
    let private = match ip {
        IpAddr::V4(v) => v.is_private(),
        IpAddr::V6(v) => v.is_unique_local(),
    };
    if !(ip.is_loopback() || (private && policy.allow_remote_lan && !policy.offline_only)) {
        return Err(endpoint_error());
    }
    if backend == LocalBackendKind::Ollama {
        if url.path() != "/" {
            return Err(endpoint_error());
        }
        url.set_path("/api/");
    } else if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| endpoint_error())?
            .push("");
    }
    Ok(url)
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
pub enum LoadState {
    Unloaded,
    Loading,
    Ready,
    Unavailable,
}

#[derive(Debug, Serialize)]
pub struct RuntimeHealth {
    pub state: LoadState,
    pub latency_ms: f64,
    pub error: Option<EngineError>,
}

/// One token per operation. Clones signal all waiters, including a request
/// that is still waiting for HTTP headers or the next chunk of a stalled body.
#[derive(Clone)]
pub struct CancellationToken(watch::Sender<bool>);

impl Default for CancellationToken {
    fn default() -> Self {
        Self(watch::channel(false).0)
    }
}

impl CancellationToken {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub async fn run<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let mut receiver = self.0.subscribe();
        let mut signal = pin!(receiver.wait_for(|value| *value));
        let mut work = pin!(work);
        poll_fn(|cx| {
            if signal.as_mut().poll(cx).is_ready() {
                Poll::Ready(Err(EngineError::new(
                    "cancelled",
                    "Local runtime request cancelled",
                )))
            } else {
                work.as_mut().poll(cx)
            }
        })
        .await
    }
}

pub struct LocalRuntimeManager {
    project_id: String,
    backend: LocalBackendKind,
    base: Url,
    client: Client,
    state: LoadState,
    child: Option<Child>,
    launch_scope: Option<String>,
    grants: HashMap<String, PermissionGrant>,
}

impl ConfiguredProvider {
    /// Attach diagnostics to the same local destination selected by the router.
    pub fn local_runtime(
        &self,
        project_id: &str,
        policy: LocalNetworkPolicy,
    ) -> Result<LocalRuntimeManager> {
        let (kind, url) = match self {
            Self::Ollama(p) => (LocalBackendKind::Ollama, p.endpoint()),
            Self::OpenAiCompatible(p) => {
                let kind = match p.id().parse::<ProviderKind>()? {
                    ProviderKind::MlxLm => LocalBackendKind::MlxServer,
                    ProviderKind::LlamaCpp => LocalBackendKind::LlamaCpp,
                    ProviderKind::LmStudio | ProviderKind::OpenAiCompatible => {
                        LocalBackendKind::OpenAiCompatibleLocal
                    }
                    _ => return Err(endpoint_error()),
                };
                (kind, p.endpoint())
            }
            _ => return Err(endpoint_error()),
        };
        LocalRuntimeManager::from_endpoint(project_id, kind, endpoint(url, kind, policy)?)
    }
}

fn transport(err: reqwest::Error) -> EngineError {
    if err.is_timeout() {
        EngineError::new("provider_timeout", "Local runtime request timed out")
    } else {
        EngineError::new("provider_connection", "Local runtime connection failed")
    }
}

fn protocol() -> EngineError {
    EngineError::new(
        "provider_protocol",
        "Local runtime returned an invalid probe response",
    )
}

fn millis(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

impl LocalRuntimeManager {
    pub fn new(
        project_id: &str,
        backend: LocalBackendKind,
        base_url: &str,
        policy: LocalNetworkPolicy,
    ) -> Result<Self> {
        let mut base = endpoint(base_url, backend, policy)?;
        if backend != LocalBackendKind::Ollama && base.path() == "/" {
            base.set_path("/v1/");
        }
        Self::from_endpoint(project_id, backend, base)
    }

    fn from_endpoint(project_id: &str, backend: LocalBackendKind, base: Url) -> Result<Self> {
        if project_id.trim().is_empty() {
            return Err(EngineError::new(
                "invalid_project",
                "A project ID is required",
            ));
        }
        // An empty explicit policy excludes every launcher/environment proxy.
        let client = network::build_client_with_timeout(
            &NetworkPolicy::default(),
            Duration::from_secs(120),
        )?;
        Ok(Self {
            project_id: project_id.into(),
            backend,
            base,
            client,
            state: LoadState::Unloaded,
            child: None,
            launch_scope: None,
            grants: HashMap::new(),
        })
    }

    pub fn state(&self) -> LoadState {
        self.state
    }
    fn ollama(&self) -> bool {
        self.backend == LocalBackendKind::Ollama
    }
    fn chat_route(&self) -> &'static str {
        if self.ollama() {
            "chat"
        } else {
            "chat/completions"
        }
    }

    async fn request(&self, route: &'static str, data: Option<&Value>) -> Result<Response> {
        let url = self.base.join(route).map_err(|_| endpoint_error())?;
        if url.origin() != self.base.origin() {
            return Err(endpoint_error());
        }
        let request = match data {
            Some(body) => self.client.post(url).json(body),
            None => self.client.get(url),
        };
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        if !status.is_success() {
            let code = match status.as_u16() {
                405 | 501 => "unsupported_capability",
                _ => "provider_rejected",
            };
            return Err(EngineError::new(
                code,
                format!("HTTP {status} from {route}"),
            ));
        }
        Ok(response)
    }

    async fn json(&self, route: &'static str, data: Option<&Value>) -> Result<Value> {
        let mut response = self.request(route, data).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if bytes.len().saturating_add(chunk.len()) > 2 << 20 {
                return Err(EngineError::new(
                    "provider_limit",
                    "Local runtime response exceeded 2 MiB",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| protocol())
    }

    async fn catalog(&self) -> Result<Vec<Value>> {
        let (route, field) = if self.ollama() {
            ("tags", "models")
        } else {
            ("models", "data")
        };
        let mut body = self.json(route, None).await?;
        match body.get_mut(field).map(Value::take) {
            Some(Value::Array(rows)) => Ok(rows),
            _ => Err(protocol()),
        }
    }

    pub async fn probe_health(&mut self) -> RuntimeHealth {
        let start = Instant::now();
        let result = if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => self.catalog().await.map(drop),
                Ok(Some(_)) => {
                    self.child = None;
                    self.launch_scope = None;
                    Err(process_error())
                }
                Err(_) => Err(process_error()),
            }
        } else {
            self.catalog().await.map(drop)
        };
        self.state = if result.is_ok() {
            LoadState::Ready
        } else {
            LoadState::Unavailable
        };
        RuntimeHealth {
            state: self.state,
            latency_ms: millis(start.elapsed()),
            error: result.err(),
        }
    }

    async fn show(&self, id: &str) -> Result<Value> {
        let show = self.json("show", Some(&json!({"model":id}))).await?;
        if !show.is_object() {
            return Err(protocol());
        }
        if ["remote_model", "remote_host"]
            .iter()
            .any(|k| !show[k].is_null() && show[k] != "")
        {
            return Err(EngineError::new(
                "unsupported_model",
                "Ollama identified a remote model",
            ));
        }
        Ok(show)
    }

    fn model_id<'a>(&self, row: &'a Value) -> Option<&'a str> {
        if self.ollama() {
            row["name"].as_str().or_else(|| row["model"].as_str())
        } else {
            row["id"].as_str()
        }
    }

    async fn model_metadata(&self, row: &Value) -> Result<Option<LocalModelMetadata>> {
        let id = self
            .model_id(row)
            .filter(|id| valid_id(id))
            .ok_or_else(protocol)?;
        let show = if self.ollama() {
            if cloud_tag(id) {
                return Ok(None);
            }
            match self.show(id).await {
                Err(e) if e.code == "unsupported_model" => return Ok(None),
                result => result?,
            }
        } else {
            Value::Null
        };
        Ok(Some(metadata(self.backend, id, row, &show)))
    }

    async fn selected_model(&self, model: &str) -> Result<LocalModelMetadata> {
        let missing = || EngineError::new("invalid_model", "Model missing from local catalog");
        if !valid_id(model) {
            return Err(missing());
        }
        let catalog = self.catalog().await?;
        let row = catalog
            .iter()
            .find(|row| self.model_id(row) == Some(model))
            .ok_or_else(missing)?;
        self.model_metadata(row).await?.ok_or_else(missing)
    }

    pub async fn discover_local_models(&self) -> Result<Vec<LocalModelMetadata>> {
        let mut models = Vec::new();
        for row in self.catalog().await? {
            if let Some(model) = self.model_metadata(&row).await? {
                models.push(model);
            }
        }
        models.sort_by(|a, b| a.model_id.cmp(&b.model_id));
        Ok(models)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}
fn cloud_tag(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.ends_with(":cloud") || lower.ends_with("-cloud")
}

fn metadata(backend: LocalBackendKind, id: &str, row: &Value, show: &Value) -> LocalModelMetadata {
    let info = &show["model_info"];
    let architecture = info["general.architecture"].as_str();
    let field = |key: &str| {
        [show, &show["details"], row, &row["details"], &row["meta"]]
            .into_iter()
            .filter_map(|source| source.get(key))
            .find(|v| !v.is_null())
    };
    let text = |key| field(key).and_then(Value::as_str).map(str::to_owned);
    let number = |key| field(key).and_then(Value::as_u64);
    let hardware_backend = match text("hardware_backend")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "cpu" => HardwareBackend::Cpu,
        "mlx" | "metal" | "apple_silicon_mlx" => HardwareBackend::AppleSiliconMlx,
        "cuda" => HardwareBackend::Cuda,
        "rocm" => HardwareBackend::Rocm,
        _ => HardwareBackend::Unknown,
    };
    LocalModelMetadata {
        model_id: id.into(),
        backend,
        hardware_backend,
        quantization: text("quantization_level").or_else(|| text("quantization")),
        family: text("family").or_else(|| architecture.map(str::to_owned)),
        parameter_size: text("parameter_size").or_else(|| {
            info["general.parameter_count"]
                .as_u64()
                .or_else(|| number("n_params"))
                .map(|v| v.to_string())
        }),
        disk_size_bytes: number("disk_size_bytes").or_else(|| number("size")),
        context_length: architecture
            .and_then(|arch| info[format!("{arch}.context_length")].as_u64())
            .or_else(|| number("context_length"))
            .or_else(|| number("max_context_length"))
            .or_else(|| number("n_ctx_train")),
    }
}

/// Paths come from the trusted host's runtime installation and model selection.
/// The manager constructs the entire argument vector itself.
pub struct RuntimeLaunch {
    pub executable: PathBuf,
    pub model_path: Option<PathBuf>,
}

#[derive(Clone, Copy)]
pub enum ProcessAction {
    Start,
    Stop,
}

fn denied() -> EngineError {
    EngineError::new(
        "permission_denied",
        "Runtime process grant or launch specification was refused",
    )
}
fn process_error() -> EngineError {
    EngineError::new(
        "runtime_process",
        "Could not start, inspect, or reap the runtime process",
    )
}

struct LaunchCommand {
    exe: PathBuf,
    args: Vec<String>,
    address: String,
    scope: String,
}

impl LocalRuntimeManager {
    fn command(&self, spec: &RuntimeLaunch) -> Result<LaunchCommand> {
        let host = self.base.host_str().ok_or_else(denied)?;
        let ip: IpAddr = host
            .trim_matches(['[', ']'])
            .parse()
            .map_err(|_| denied())?;
        if !ip.is_loopback() || self.base.scheme() != "http" || !spec.executable.is_absolute() {
            return Err(denied());
        }
        let exe = spec.executable.canonicalize().map_err(|_| denied())?;
        let port = self
            .base
            .port_or_known_default()
            .ok_or_else(denied)?
            .to_string();
        let address = format!("{host}:{port}");
        let (name, args) = match (self.backend, &spec.model_path) {
            (LocalBackendKind::Ollama, None) => ("ollama", vec!["serve".into()]),
            (LocalBackendKind::MlxServer | LocalBackendKind::LlamaCpp, Some(model))
                if model.is_absolute() && self.base.path() == "/v1/" =>
            {
                let model = model.canonicalize().map_err(|_| denied())?;
                let name = match self.backend {
                    LocalBackendKind::MlxServer if model.is_dir() => "mlx_lm.server",
                    LocalBackendKind::LlamaCpp if model.is_file() => "llama-server",
                    _ => return Err(denied()),
                };
                (
                    name,
                    vec![
                        "--host".into(),
                        ip.to_string(),
                        "--port".into(),
                        port,
                        "--model".into(),
                        model.to_str().ok_or_else(denied)?.into(),
                    ],
                )
            }
            _ => return Err(denied()),
        };
        if !exe.is_file() || exe.file_name() != Some(name.as_ref()) {
            return Err(denied());
        }
        let binding = json!([
            self.project_id,
            self.backend,
            self.base.as_str(),
            exe.to_str().ok_or_else(denied)?,
            args
        ]);
        let scope = format!("{:x}", Sha256::digest(binding.to_string().as_bytes()));
        Ok(LaunchCommand {
            exe,
            args,
            address,
            scope,
        })
    }

    pub fn process_capability(
        &self,
        spec: &RuntimeLaunch,
        action: ProcessAction,
    ) -> Result<CapabilityRef> {
        Ok(process_capability(self.command(spec)?.scope, action))
    }

    /// Host-only admission point. The host authenticates the issuer and the
    /// user's approval before registering an exact grant with this manager.
    pub fn register_grant(&mut self, grant: PermissionGrant) -> Result<()> {
        grant.validate()?;
        if grant.project_id != self.project_id {
            return Err(denied());
        }
        self.grants.insert(grant.grant_id.clone(), grant);
        Ok(())
    }

    fn authorize(&self, grant: &PermissionGrant, scope: &str, action: ProcessAction) -> Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| denied())?
            .as_micros();
        if self.grants.get(&grant.grant_id) != Some(grant)
            || grant.capability != process_capability(scope.to_owned(), action)
            || grant
                .scope_digest
                .as_deref()
                .is_some_and(|digest| digest != scope)
            || grant
                .issued_at
                .parse::<u128>()
                .map_or(true, |issued| issued > now)
            || grant
                .expires_at
                .as_deref()
                .is_some_and(|expires| expires.parse::<u128>().map_or(true, |end| end <= now))
        {
            return Err(denied());
        }
        Ok(())
    }

    fn consume(&mut self, grant: &PermissionGrant) {
        if grant.single_use {
            self.grants.remove(&grant.grant_id);
        }
    }

    pub fn start(&mut self, spec: &RuntimeLaunch, grant: &PermissionGrant) -> Result<u32> {
        let launch = self.command(spec)?;
        self.authorize(grant, &launch.scope, ProcessAction::Start)?;
        if self.child.is_some() {
            return Err(EngineError::new(
                "runtime_busy",
                "Manager already owns a process",
            ));
        }
        let mut cmd = Command::new(&launch.exe);
        cmd.args(&launch.args)
            .env_clear()
            .env("OLLAMA_HOST", launch.address)
            .env("OLLAMA_NO_CLOUD", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(home) = std::env::var_os("HOME") {
            cmd.env("HOME", home);
        }
        cmd.current_dir(launch.exe.parent().ok_or_else(denied)?);
        let child = cmd.spawn().map_err(|_| process_error())?;
        let pid = child.id();
        self.child = Some(child);
        self.launch_scope = Some(launch.scope);
        self.state = LoadState::Loading;
        self.consume(grant);
        Ok(pid)
    }

    pub fn stop(&mut self, grant: &PermissionGrant) -> Result<()> {
        self.authorize(
            grant,
            self.launch_scope.as_deref().ok_or_else(denied)?,
            ProcessAction::Stop,
        )?;
        self.reap()?;
        self.consume(grant);
        Ok(())
    }

    fn reap(&mut self) -> Result<()> {
        if let Some(child) = &mut self.child {
            if child.try_wait().map_err(|_| process_error())?.is_none() {
                child.kill().map_err(|_| process_error())?;
                child.wait().map_err(|_| process_error())?;
            }
        }
        self.child = None;
        self.launch_scope = None;
        self.state = LoadState::Unloaded;
        Ok(())
    }
}

fn process_capability(scope: String, action: ProcessAction) -> CapabilityRef {
    let id = match action {
        ProcessAction::Start => "local_runtime.start",
        ProcessAction::Stop => "local_runtime.stop",
    };
    CapabilityRef {
        capability_id: id.into(),
        scope,
        version: "1".into(),
        read_only: false,
    }
}

impl Drop for LocalRuntimeManager {
    fn drop(&mut self) {
        let _ = self.reap();
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
pub enum CapabilityVerificationStatus {
    Verified,
    Unsupported,
    Failed,
    Unverified,
}

#[derive(Debug, Serialize)]
pub struct CapabilityEvidence {
    pub status: CapabilityVerificationStatus,
    pub observed_at_unix_ms: u128,
    pub note: String,
}

impl CapabilityEvidence {
    fn new(status: CapabilityVerificationStatus, note: String) -> Self {
        Self {
            status,
            note,
            observed_at_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        }
    }

    fn observed(result: Result<()>, success: &str) -> Self {
        use CapabilityVerificationStatus::*;
        match result {
            Ok(()) => Self::new(Verified, success.into()),
            Err(e) if e.code == "unsupported_capability" => Self::new(Unsupported, e.to_string()),
            Err(e) => Self::new(Failed, e.to_string()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VerifiedCapabilities {
    pub model_id: String,
    pub backend: LocalBackendKind,
    pub streaming: CapabilityEvidence,
    pub structured_json: CapabilityEvidence,
    pub tool_calling: CapabilityEvidence,
    pub embeddings: CapabilityEvidence,
    pub vision: CapabilityEvidence,
}

struct StreamSample {
    first_text: Duration,
    total: Duration,
    output_tokens: Option<u64>,
}

impl LocalRuntimeManager {
    fn chat(&self, model: &str, prompt: &str, streaming: bool) -> Value {
        let mut body =
            json!({"model":model,"stream":streaming,"messages":[{"role":"user","content":prompt}]});
        if self.ollama() {
            body["options"] = json!({"temperature":0,"num_predict":64});
        } else {
            body["temperature"] = json!(0);
            body["max_tokens"] = json!(64);
        }
        body
    }

    fn message<'a>(&self, reply: &'a Value) -> Result<&'a Value> {
        let msg = if self.ollama() {
            &reply["message"]
        } else {
            &reply["choices"][0]["message"]
        };
        if msg["role"] != "assistant" {
            return Err(protocol());
        }
        Ok(msg)
    }

    async fn sample(&self, model: &str, measure_usage: bool) -> Result<StreamSample> {
        let mut body = self.chat(model, "Count from one to eight in English.", true);
        if measure_usage && !self.ollama() {
            body["stream_options"] = json!({"include_usage":true});
        }
        let start = Instant::now();
        let mut response = self.request(self.chat_route(), Some(&body)).await?;
        let mut first_text = None;
        let mut observe = |ModelDelta::Text(_)| {
            first_text.get_or_insert_with(|| start.elapsed());
            Ok(())
        };
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        let end = if self.ollama() {
            if !mime.eq_ignore_ascii_case("application/x-ndjson") {
                return Err(protocol());
            }
            let mut decoder = stream::ChatStream::default();
            while let Some(chunk) = response.chunk().await.map_err(transport)? {
                decoder.push(&chunk, &mut observe)?;
            }
            decoder.finish(&mut observe)?
        } else {
            if !mime.eq_ignore_ascii_case("text/event-stream") {
                return Err(protocol());
            }
            let mut decoder = sse::ChatStream::default();
            while let Some(chunk) = response.chunk().await.map_err(transport)? {
                if decoder.push(&chunk, &mut observe)? {
                    break;
                }
            }
            decoder.finish()?
        };
        Ok(StreamSample {
            first_text: first_text.ok_or_else(protocol)?,
            total: start.elapsed(),
            output_tokens: end.usage.output_tokens,
        })
    }

    async fn structured(&self, model: &str) -> Result<()> {
        let schema = json!({
            "type":"object",
            "properties":{"probe":{"type":"integer","enum":[17]}},
            "required":["probe"],
            "additionalProperties":false
        });
        let mut body = self.chat(
            model,
            "Return a JSON object satisfying the supplied schema.",
            false,
        );
        if self.ollama() {
            body["format"] = schema;
        } else {
            body["response_format"] = json!({"type":"json_schema","json_schema":{"name":"probe","strict":true,"schema":schema}});
        }
        let reply = self.json(self.chat_route(), Some(&body)).await?;
        let text = self.message(&reply)?["content"]
            .as_str()
            .ok_or_else(protocol)?;
        let parsed: Value = serde_json::from_str(text).map_err(|_| protocol())?;
        if parsed != json!({"probe":17}) {
            return Err(protocol());
        }
        Ok(())
    }

    async fn tool_round_trip(&self, model: &str) -> Result<()> {
        let mut body = self.chat(
            model,
            "Call probe_echo with n=7. Then repeat only the tool result.",
            false,
        );
        body["tools"] = json!([{"type":"function","function":{
            "name":"probe_echo",
            "description":"Get the probe result",
            "parameters":{
                "type":"object", "properties":{"n":{"type":"integer"}},
                "required":["n"], "additionalProperties":false
            }
        }}]);
        let reply = self.json(self.chat_route(), Some(&body)).await?;
        let msg = self.message(&reply)?;
        let calls = msg["tool_calls"]
            .as_array()
            .filter(|c| c.len() == 1)
            .ok_or_else(protocol)?;
        let call = &calls[0];
        let func = &call["function"];
        let args: Value = if self.ollama() {
            func["arguments"].clone()
        } else {
            if call["type"] != "function" {
                return Err(protocol());
            }
            serde_json::from_str(func["arguments"].as_str().ok_or_else(protocol)?)
                .map_err(|_| protocol())?
        };
        if func["name"] != "probe_echo" || args != json!({"n":7}) {
            return Err(protocol());
        }
        // Only this inert, built-in tool is available to the probe.
        let result = uuid::Uuid::new_v4().simple().to_string();
        let mut tool = json!({"role":"tool","content":result});
        let mut history_call = json!({"function":{"name":"probe_echo","arguments":args}});
        if self.ollama() {
            tool["tool_name"] = json!("probe_echo");
        } else {
            let id = call["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))
                .ok_or_else(protocol)?;
            history_call["id"] = json!(id);
            history_call["type"] = json!("function");
            history_call["function"]["arguments"] = json!(args.to_string());
            tool["tool_call_id"] = json!(id);
        }
        let messages = body["messages"].as_array_mut().ok_or_else(protocol)?;
        messages.push(json!({"role":"assistant","content":"","tool_calls":[history_call]}));
        messages.push(tool);
        let reply = self.json(self.chat_route(), Some(&body)).await?;
        let final_msg = self.message(&reply)?;
        if final_msg["content"].as_str().map(str::trim) != Some(result.as_str())
            || final_msg["tool_calls"]
                .as_array()
                .is_some_and(|c| !c.is_empty())
        {
            return Err(protocol());
        }
        Ok(())
    }

    async fn embeddings(&self, model: &str) -> Result<()> {
        let route = if self.ollama() { "embed" } else { "embeddings" };
        let reply = self
            .json(route, Some(&json!({"model":model,"input":"probe"})))
            .await?;
        let vec = if self.ollama() {
            &reply["embeddings"][0]
        } else {
            &reply["data"][0]["embedding"]
        };
        if vec.as_array().is_some_and(|items| {
            !items.is_empty() && items.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))
        }) {
            Ok(())
        } else {
            Err(protocol())
        }
    }

    pub async fn probe_model_capabilities(
        &self,
        model: &str,
        cancel: &CancellationToken,
    ) -> Result<VerifiedCapabilities> {
        cancel.run(async {
            self.selected_model(model).await?;
            Ok(VerifiedCapabilities {
                model_id: model.into(),
                backend: self.backend,
                streaming: CapabilityEvidence::observed(
                    self.sample(model, false).await.map(drop),
                    "Decoded assistant text and a terminal streaming frame",
                ),
                structured_json: CapabilityEvidence::observed(
                    self.structured(model).await,
                    "Assistant JSON matched the complete requested schema",
                ),
                tool_calling: CapabilityEvidence::observed(
                    self.tool_round_trip(model).await,
                    "Validated probe_echo arguments and the assistant's response to its tool result",
                ),
                embeddings: CapabilityEvidence::observed(
                    self.embeddings(model).await,
                    "Received a nonempty finite numeric vector",
                ),
                vision: CapabilityEvidence::new(
                    CapabilityVerificationStatus::Unverified,
                    "No image probe performed".into(),
                ),
            })
        }).await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ExecutionOrigin {
    LoopbackTestServer,
    RealLocalRuntime,
}

/// Hardware evidence is independent of artifact integrity verification in core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VerificationLevel {
    PendingHardware,
    Unverified,
}

#[derive(Debug, Serialize)]
pub struct LocalBenchmarkReport {
    pub model: LocalModelMetadata,
    pub execution_origin: ExecutionOrigin,
    pub hardware_verification: VerificationLevel,
    pub ttft_ms: f64,
    pub total_duration_ms: f64,
    pub output_tokens: Option<u64>,
    pub tokens_per_second: Option<f64>,
    pub load_time_ms: Option<f64>,
    pub peak_rss_bytes: Option<u64>,
    pub cancel_latency_ms: Option<f64>,
    pub tool_call_attempts: u32,
    pub tool_call_success_rate: f64,
}

fn peak_rss() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let fields = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    let mut parts = fields.split_whitespace();
    let kib = parts.next()?.parse::<u64>().ok()?;
    (parts.next()? == "kB")
        .then(|| kib.checked_mul(1024))
        .flatten()
}

impl LocalRuntimeManager {
    async fn measure_cancel(&self, model: &str) -> Result<Option<f64>> {
        let body = self.chat(model, "Count slowly from one to sixty.", true);
        let mut response = self.request(self.chat_route(), Some(&body)).await?;
        let token = CancellationToken::default();
        let mut reader = pin!(token.run(async move {
            let mut total = 0usize;
            while let Some(chunk) = response.chunk().await.map_err(transport)? {
                total = total.saturating_add(chunk.len());
                if total > 8 << 20 {
                    return Err(protocol());
                }
            }
            Ok(())
        }));
        // Poll once to establish an actual pending HTTP body read. A fully
        // buffered response cannot supply a cancellation latency measurement.
        if let Poll::Ready(result) = poll_fn(|cx| Poll::Ready(reader.as_mut().poll(cx))).await {
            return result.map(|_| None);
        }
        let start = Instant::now();
        token.cancel();
        match reader.await {
            Err(e) if e.code == "cancelled" => Ok(Some(millis(start.elapsed()))),
            Err(e) => Err(e),
            Ok(()) => Ok(None),
        }
    }

    pub async fn run_local_benchmark(
        &self,
        model: &str,
        origin: ExecutionOrigin,
        cancel: &CancellationToken,
    ) -> Result<LocalBenchmarkReport> {
        cancel
            .run(async {
                if origin == ExecutionOrigin::LoopbackTestServer
                    && !self
                        .base
                        .host_str()
                        .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
                        .is_some_and(|ip| ip.is_loopback())
                {
                    return Err(endpoint_error());
                }
                let metadata = self.selected_model(model).await?;
                let hardware_verification = if self.backend == LocalBackendKind::MlxServer
                    || matches!(
                        metadata.hardware_backend,
                        HardwareBackend::AppleSiliconMlx
                            | HardwareBackend::Cuda
                            | HardwareBackend::Rocm
                    ) {
                    VerificationLevel::PendingHardware
                } else {
                    VerificationLevel::Unverified
                };

                let warmup = self.chat(model, "Reply OK.", false);
                let reply = self.json(self.chat_route(), Some(&warmup)).await?;
                self.message(&reply)?;
                let load_time_ms = self
                    .ollama()
                    .then(|| reply["load_duration"].as_u64())
                    .flatten()
                    .map(|ns| ns as f64 / 1_000_000.0);
                let sample = self.sample(model, true).await?;
                let mut successes = 0u32;
                let attempts = 3;
                for _ in 0..attempts {
                    if self.tool_round_trip(model).await.is_ok() {
                        successes += 1;
                    }
                }
                let cancel_latency_ms = self.measure_cancel(model).await?;
                Ok(LocalBenchmarkReport {
                    model: metadata,
                    execution_origin: origin,
                    hardware_verification,
                    ttft_ms: millis(sample.first_text),
                    total_duration_ms: millis(sample.total),
                    output_tokens: sample.output_tokens,
                    tokens_per_second: sample
                        .output_tokens
                        .map(|n| n as f64 / sample.total.as_secs_f64()),
                    load_time_ms,
                    peak_rss_bytes: peak_rss(),
                    cancel_latency_ms,
                    tool_call_attempts: attempts,
                    tool_call_success_rate: f64::from(successes) / f64::from(attempts),
                })
            })
            .await
    }
}
