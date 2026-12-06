#![forbid(unsafe_code)]

#[cfg(unix)]
use athena_core::v040::PermissionGrant;
use athena_providers::{local_runtime::*, ConfiguredProvider, ProviderKind};
use serde_json::{json, Value};
use std::{
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinHandle,
    time::{sleep, timeout},
};

const GOOD: &str = "plain";
const BAD: &str = "super-tool-vision-70b";

#[derive(Default)]
struct Observations {
    requests: Mutex<Vec<(String, Value)>>,
    slow_started: watch::Sender<bool>,
    slow_closed: watch::Sender<bool>,
}
struct Server {
    origin: String,
    observed: Arc<Observations>,
    accept: JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl Server {
    async fn start() -> Self {
        let tcp = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("loopback TCP listener");
        let origin = format!("http://{}", tcp.local_addr().unwrap());
        let observed = Arc::new(Observations::default());
        let state = Arc::clone(&observed);
        let accept = tokio::spawn(async move {
            loop {
                let (socket, _) = tcp.accept().await.unwrap();
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    let _ = serve(socket, &state).await;
                });
            }
        });
        Self {
            origin,
            observed,
            accept,
        }
    }

    fn manager(&self, backend: LocalBackendKind) -> LocalRuntimeManager {
        LocalRuntimeManager::new(
            "project",
            backend,
            &self.origin,
            LocalNetworkPolicy::default(),
        )
        .unwrap()
    }
}

async fn serve(socket: TcpStream, observations: &Observations) -> io::Result<()> {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let mut request = line.split_whitespace();
    let method = request.next().unwrap_or_default().to_owned();
    let route = request.next().unwrap_or_default().to_owned();
    let mut length = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).await?;
    let data: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    observations
        .requests
        .lock()
        .unwrap()
        .push((route.clone(), data.clone()));
    let mut socket = reader.into_inner();
    let payload = match (method.as_str(), route.as_str()) {
        ("GET", "/api/tags") => json!({"models":[{"name":GOOD,"size":12345,"details":{"parameter_size":"7B"}},{"name":"relay"},{"name":"demo:cloud"}]}),
        ("POST", "/api/show") if data["model"] == "relay" => json!({"remote_host":"https://cloud.invalid"}),
        ("POST", "/api/show") => json!({"capabilities":["completion","tools","vision"],
            "details":{"quantization_level":"Q4_K_M","family":"llama"},
            "model_info":{"general.architecture":"llama","llama.context_length":8192}}),
        ("GET", "/v1/models") => json!({"data":[{"id":GOOD,"context_length":4096,"quantization":"int4","hardware_backend":"metal","family":"llama","parameter_size":"7B","size":789},
            {"id":"slow"},{"id":"cuda-model","hardware_backend":"cuda"},{"id":"amd-model","hardware_backend":"rocm"},{"id":BAD,"capabilities":["vision","tools"]}]}),
        ("POST", "/v1/embeddings") if data["model"] == BAD => json!({"data":[{"embedding":["no"]}]}),
        ("POST", "/v1/embeddings") if data["input"] == "probe" => json!({"data":[{"embedding":[0.1,-0.2]}]}),
        ("POST", "/api/embed") if data["input"] == "probe" => json!({"embeddings":[[0.1,-0.2]]}),
        ("POST", "/api/chat" | "/v1/chat/completions") => {
            let ollama = route == "/api/chat";
            if data["stream"] == true {
                return write_stream(&mut socket, &data, ollama, observations).await;
            }
            let messages = &data["messages"];
            let mut msg = json!({"role":"assistant","content":"OK"});
            if messages[2]["role"] == "tool" {
                let tool = &messages[2];
                if (ollama && tool["tool_name"] == "probe_echo") || (!ollama && tool["tool_call_id"] == "call-7") {
                    msg["content"] = tool["content"].clone();
                }
            } else if !data["tools"].is_null() {
                if data["model"] == BAD {
                    return json_response(&mut socket,"405 Method Not Allowed",json!({"error":"no tools"})).await;
                }
                let args = if ollama {json!({"n":7})} else {json!("{\"n\":7}")};
                msg["tool_calls"] = json!([{"id":"call-7","type":"function","function":{
                    "name":data["tools"][0]["function"]["name"],"arguments":args}}]);
            } else if !data["format"].is_null() || data["response_format"]["type"] == "json_schema" {
                let schema = if ollama { &data["format"] } else { &data["response_format"]["json_schema"]["schema"] };
                let n = &schema["properties"]["probe"]["enum"][0];
                msg["content"] = if data["model"] == BAD { json!("{\"probe\":false}") } else { json!(json!({"probe":n}).to_string()) };
            }
            if ollama { json!({"message":msg,"done":true,"load_duration":3_500_000}) }
            else { json!({"choices":[{"message":msg}]}) }
        }
        ("GET", "/redirect/models") => return socket.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /escaped\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await,
        ("GET", "/external/models") => return socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://192.0.2.1/escaped\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await,
        _ => return json_response(&mut socket,"404 Not Found",json!({})).await,
    };
    json_response(&mut socket, "200 OK", payload).await
}

async fn json_response(socket: &mut TcpStream, status: &str, value: Value) -> io::Result<()> {
    let body = value.to_string();
    socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await
}

async fn write_stream(
    socket: &mut TcpStream,
    data: &Value,
    ollama: bool,
    observed: &Observations,
) -> io::Result<()> {
    let (mime, first, last) = if ollama {
        ("application/x-ndjson", "{\"done\":false,\"message\":{\"role\":\"assistant\",\"content\":\"one\"}}\n".to_owned(),
        "{\"done\":true,\"message\":{\"role\":\"assistant\",\"content\":\" two\"},\"eval_count\":2}\n".to_owned())
    } else {
        let usage = if data["stream_options"]["include_usage"] == true {
            "data: {\"choices\":[],\"usage\":{\"completion_tokens\":2}}\n\n"
        } else {
            ""
        };
        ("text/event-stream","data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"one\"}}]}\n\n".to_owned(),
        format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\" two\"}},\"finish_reason\":\"stop\"}}]}}\n\n{usage}data: [DONE]\n\n"))
    };
    let length = first.len() + last.len();
    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    if data["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .contains("slowly")
        || data["model"] == "slow"
    {
        observed.slow_started.send_replace(true);
        let mut buf = [0; 1];
        match timeout(Duration::from_secs(3), socket.read(&mut buf)).await {
            Ok(Ok(0)) => {
                observed.slow_closed.send_replace(true);
            }
            Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionReset => {
                observed.slow_closed.send_replace(true);
            }
            _ => {}
        }
        return Ok(());
    }
    sleep(Duration::from_millis(8)).await;
    socket.write_all(first.as_bytes()).await?;
    sleep(Duration::from_millis(12)).await;
    socket.write_all(last.as_bytes()).await
}

async fn observed(flag: &watch::Sender<bool>) {
    timeout(Duration::from_secs(2), flag.subscribe().wait_for(|v| *v))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn ollama_discovery_merges_tags_and_show_and_excludes_cloud() {
    let s = Server::start().await;
    let m = s
        .manager(LocalBackendKind::Ollama)
        .discover_local_models()
        .await
        .unwrap();
    assert_eq!(m.len(), 1);
    let m = &m[0];
    assert_eq!(m.model_id, GOOD);
    assert_eq!(m.quantization.as_deref(), Some("Q4_K_M"));
    assert_eq!(m.parameter_size.as_deref(), Some("7B"));
    assert_eq!(m.context_length, Some(8192));
    assert_eq!(m.family.as_deref(), Some("llama"));
    assert_eq!(m.disk_size_bytes, Some(12345));
    assert_eq!(m.hardware_backend, HardwareBackend::Unknown);
}

#[tokio::test]
async fn compatible_discovery_uses_existing_provider_selection() {
    let s = Server::start().await;
    for (kind, backend) in [
        (ProviderKind::MlxLm, LocalBackendKind::MlxServer),
        (ProviderKind::LlamaCpp, LocalBackendKind::LlamaCpp),
        (
            ProviderKind::OpenAiCompatible,
            LocalBackendKind::OpenAiCompatibleLocal,
        ),
    ] {
        let provider =
            ConfiguredProvider::new(kind, Some(&format!("{}/v1", s.origin)), None, None).unwrap();
        let rt = provider
            .local_runtime("project", LocalNetworkPolicy::default())
            .unwrap();
        let models = rt.discover_local_models().await.unwrap();
        let model = models.iter().find(|m| m.model_id == GOOD).unwrap();
        assert_eq!(model.backend, backend);
        assert_eq!(model.quantization.as_deref(), Some("int4"));
        assert_eq!(model.context_length, Some(4096));
        assert_eq!(model.disk_size_bytes, Some(789));
        assert_eq!(model.hardware_backend, HardwareBackend::AppleSiliconMlx);
        assert_eq!(
            models
                .iter()
                .find(|m| m.model_id == BAD)
                .unwrap()
                .hardware_backend,
            HardwareBackend::Unknown
        );
    }
}

fn accepts(url: &str, policy: LocalNetworkPolicy) -> bool {
    LocalRuntimeManager::new("p", LocalBackendKind::MlxServer, url, policy).is_ok()
}

#[test]
fn endpoint_rejects_ssrf_destinations_and_requires_explicit_lan_opt_in() {
    let lan = LocalNetworkPolicy {
        allow_remote_lan: true,
        offline_only: false,
    };
    for url in [
        "http://example.org",
        "http://localhost.example.org",
        "file:///tmp/server",
        "ftp://127.0.0.1",
        "http://user@127.0.0.1",
        "http://127.0.0.1?target=lan",
        "http://169.254.169.254",
        "https://8.8.8.8",
        "http://0.0.0.0",
        "http://[ff02::1]",
    ] {
        assert!(!accepts(url, lan), "{url}");
    }
    for url in ["http://192.168.1.7", "https://[fd00::1]"] {
        assert!(accepts(url, lan));
        assert!(!accepts(
            url,
            LocalNetworkPolicy {
                allow_remote_lan: false,
                ..lan
            }
        ));
        assert!(!accepts(
            url,
            LocalNetworkPolicy {
                offline_only: true,
                ..lan
            }
        ));
    }
    for url in ["http://localhost:8080", "https://127.0.0.2", "http://[::1]"] {
        assert!(accepts(url, LocalNetworkPolicy::default()));
    }
}

#[tokio::test]
async fn offline_client_never_follows_local_or_external_redirects() {
    let s = Server::start().await;
    for path in ["external", "redirect"] {
        let rt = LocalRuntimeManager::new(
            "p",
            LocalBackendKind::MlxServer,
            &format!("{}/{path}/", s.origin),
            LocalNetworkPolicy {
                offline_only: true,
                allow_remote_lan: true,
            },
        )
        .unwrap();
        let err = rt.discover_local_models().await.unwrap_err();
        assert_eq!(err.code, "provider_rejected");
        assert!(err.message.contains("30"));
    }
    assert_eq!(s.observed.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn capabilities_never_trust_model_names_or_claims() {
    let s = Server::start().await;
    let caps = s
        .manager(LocalBackendKind::MlxServer)
        .probe_model_capabilities(BAD, &Default::default())
        .await
        .unwrap();
    use CapabilityVerificationStatus::*;
    assert_eq!(caps.tool_calling.status, Unsupported);
    assert!(caps.tool_calling.note.contains("405"));
    assert_eq!(caps.structured_json.status, Failed);
    assert_eq!(caps.embeddings.status, Failed);
    assert_eq!(caps.vision.status, Unverified);
}

#[tokio::test]
async fn verifies_live_ndjson_sse_schema_tool_round_trip_and_embeddings() {
    let s = Server::start().await;
    for backend in [LocalBackendKind::Ollama, LocalBackendKind::MlxServer] {
        let caps = s
            .manager(backend)
            .probe_model_capabilities(GOOD, &Default::default())
            .await
            .unwrap();
        for probe in [
            caps.streaming,
            caps.structured_json,
            caps.tool_calling,
            caps.embeddings,
        ] {
            assert_eq!(
                probe.status,
                CapabilityVerificationStatus::Verified,
                "{}",
                probe.note
            );
            assert!(probe.observed_at_unix_ms > 0 && !probe.note.is_empty());
        }
        assert_eq!(caps.vision.status, CapabilityVerificationStatus::Unverified);
    }
}

#[tokio::test]
async fn measures_ttft_usage_duration_load_rss_and_tool_rate() {
    let s = Server::start().await;
    for backend in [
        LocalBackendKind::Ollama,
        LocalBackendKind::OpenAiCompatibleLocal,
    ] {
        let report = s
            .manager(backend)
            .run_local_benchmark(
                GOOD,
                ExecutionOrigin::LoopbackTestServer,
                &Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(report.execution_origin, ExecutionOrigin::LoopbackTestServer);
        assert!(report.ttft_ms > 0.0 && report.total_duration_ms >= report.ttft_ms);
        assert_eq!(report.output_tokens, Some(2));
        assert!(report.tokens_per_second.unwrap() > 0.0);
        assert_eq!(report.tool_call_attempts, 3);
        assert_eq!(report.tool_call_success_rate, 1.0);
        assert_eq!(
            report.load_time_ms,
            (backend == LocalBackendKind::Ollama).then_some(3.5)
        );
        #[cfg(target_os = "linux")]
        assert!(report.peak_rss_bytes.unwrap() > 0);
        assert!(report.cancel_latency_ms.unwrap() < 1000.0);
    }
    observed(&s.observed.slow_closed).await;
}

#[tokio::test]
async fn cancellation_wakes_stalled_reader_and_closes_connection() {
    let s = Server::start().await;
    let manager = s.manager(LocalBackendKind::MlxServer);
    let token = CancellationToken::default();
    let waiter = token.clone();
    let task = tokio::spawn(async move { manager.probe_model_capabilities("slow", &waiter).await });
    observed(&s.observed.slow_started).await;
    let start = Instant::now();
    token.cancel();
    let err = timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code, "cancelled");
    observed(&s.observed.slow_closed).await;
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(s.observed.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn health_tracks_a_real_catalog_response_then_loss_of_the_server() {
    let mut s = Server::start().await;
    let mut rt = s.manager(LocalBackendKind::Ollama);
    assert_eq!(rt.state(), LoadState::Unloaded);
    let health = rt.probe_health().await;
    assert_eq!(health.state, LoadState::Ready);
    assert!(health.latency_ms >= 0.0 && health.latency_ms.is_finite() && health.error.is_none());
    s.accept.abort();
    assert!((&mut s.accept).await.unwrap_err().is_cancelled());
    assert_eq!(rt.probe_health().await.state, LoadState::Unavailable);
}

#[tokio::test]
async fn hardware_claims_and_mlx_protocol_stay_pending() {
    let s = Server::start().await;
    for (backend, model) in [
        (LocalBackendKind::MlxServer, BAD),
        (LocalBackendKind::OpenAiCompatibleLocal, "cuda-model"),
        (LocalBackendKind::LlamaCpp, "amd-model"),
    ] {
        let report = s
            .manager(backend)
            .run_local_benchmark(
                model,
                ExecutionOrigin::LoopbackTestServer,
                &Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            report.hardware_verification,
            VerificationLevel::PendingHardware
        );
        if model == BAD {
            assert_eq!(report.tool_call_success_rate, 0.0);
        }
    }
}

#[cfg(unix)]
fn fixture_process() -> (tempfile::TempDir, RuntimeLaunch, LocalRuntimeManager) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("ollama");
    std::fs::write(
        &exe,
        "#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = serve ] || exit 2\nexec /bin/sleep 120\n",
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    let manager = LocalRuntimeManager::new(
        "project",
        LocalBackendKind::Ollama,
        "http://127.0.0.1:11434",
        Default::default(),
    )
    .unwrap();
    (
        dir,
        RuntimeLaunch {
            executable: exe,
            model_path: None,
        },
        manager,
    )
}

#[cfg(unix)]
fn grant(
    rt: &LocalRuntimeManager,
    spec: &RuntimeLaunch,
    id: &str,
    action: ProcessAction,
) -> PermissionGrant {
    PermissionGrant {
        grant_id: id.into(),
        project_id: "project".into(),
        capability: rt.process_capability(spec, action).unwrap(),
        single_use: true,
        issued_at: "1".into(),
        expires_at: None,
        scope_digest: None,
    }
}

#[cfg(unix)]
#[test]
fn lifecycle_requires_exact_registered_action_and_reaps_after_stop_and_drop() {
    let (_dir, spec, mut rt) = fixture_process();
    let mut start = grant(&rt, &spec, "start", ProcessAction::Start);
    let stop = grant(&rt, &spec, "stop", ProcessAction::Stop);
    assert!(rt.start(&spec, &start).is_err());
    rt.register_grant(start.clone()).unwrap();
    rt.register_grant(stop.clone()).unwrap();
    let mut modified = start.clone();
    modified.single_use = false;
    assert!(rt.start(&spec, &modified).is_err());
    assert!(rt.start(&spec, &stop).is_err());
    let pid = rt.start(&spec, &start).unwrap();
    assert!(pid > 0);
    assert_eq!(rt.state(), LoadState::Loading);
    assert!(rt.stop(&start).is_err());
    rt.stop(&stop).unwrap();
    assert_eq!(rt.state(), LoadState::Unloaded);
    #[cfg(target_os = "linux")]
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    assert!(rt.start(&spec, &start).is_err());
    start.grant_id = "next-start".into();
    rt.register_grant(start.clone()).unwrap();
    let pid = rt.start(&spec, &start).unwrap();
    assert!(pid > 0);
    drop(rt);
    #[cfg(target_os = "linux")]
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
}

#[cfg(unix)]
#[test]
fn lifecycle_rejects_expired_wrong_scope_and_nonallowlisted_programs() {
    let (_dir, mut spec, mut rt) = fixture_process();
    let mut expired = grant(&rt, &spec, "expired", ProcessAction::Start);
    expired.expires_at = Some("2".into());
    rt.register_grant(expired.clone()).unwrap();
    assert!(rt.start(&spec, &expired).is_err());
    let mut wrong = grant(&rt, &spec, "wrong", ProcessAction::Start);
    wrong.capability.scope = "another runtime".into();
    rt.register_grant(wrong.clone()).unwrap();
    assert!(rt.start(&spec, &wrong).is_err());
    spec.executable = "/bin/sh".into();
    assert!(rt.process_capability(&spec, ProcessAction::Start).is_err());
    spec.executable = "ollama".into();
    assert!(rt.process_capability(&spec, ProcessAction::Start).is_err());
}

#[tokio::test]
async fn pre_cancelled_token_never_polls_work() {
    let token = CancellationToken::default();
    token.cancel();
    let mut polled = false;
    let result = token
        .run(async {
            polled = true;
            Ok(())
        })
        .await;
    assert!(!polled);
    assert_eq!(result.unwrap_err().code, "cancelled");
}
