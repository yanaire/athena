//! The public hostname is read from a supervised connector. Stop serving
//! that name whenever its loopback origin or registration stops matching.
use super::*;
use std::{process::Stdio, time::Instant};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::mpsc,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(super) struct Connector {
    origin: String,
    stop: CancellationToken,
    task: JoinHandle<()>,
}
pub(super) async fn register(host: &Shared, cfg: &mut Value) -> Result<()> {
    let register = if let Some(tunnel) = cfg["endpointRuntime"]["tunnelId"].as_str() {
        let body = proof::recovery(host, cfg, Some(tunnel))?;
        let reply = relay(host, cfg, "tunnel/recovery", body).await?;
        match s(&reply, "status") {
            "ready" => true,
            "recovery_required" => false,
            _ => bail!("Relay did not confirm this machine"),
        }
    } else {
        false
    };
    if !register {
        let body = proof::recovery(host, cfg, None)?;
        let reply = relay(host, cfg, "tunnel", body).await?;
        ensure!(
            reply["endpointRuntime"]["providerKind"] == "cloudflare_tunnel",
            "Tunnel recovery failed"
        );
        cfg["endpointRuntime"] = reply["endpointRuntime"].clone();
        *cfg = validate(cfg)?;
    }
    cfg["confirmedOrigin"] = proof::local_origin(host)?;
    Ok(())
}
pub(super) async fn stop(host: &Host) {
    let mut current = host.connect.task.lock().await;
    if let Some(Connector { stop, mut task, .. }) = current.take() {
        stop.cancel();
        if tokio::time::timeout(Duration::from_secs(4), &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
    host.connect
        .facts
        .send_replace(json!({"status":"disabled"}));
    host.connect.reachable.send_replace(Value::Null);
}
fn launch(exe: &str, token: &str, http2: bool) -> Result<Child> {
    let mut child = Command::new(exe);
    child.args([
        "tunnel",
        "--no-autoupdate",
        "--loglevel",
        "info",
        "--output",
        "default",
        "--metrics",
        "127.0.0.1:0",
    ]);
    if http2 {
        child.args(["--protocol", "http2"]);
    }
    if std::env::var_os("TUNNEL_POST_QUANTUM").is_none() {
        child.env("TUNNEL_POST_QUANTUM", "true");
    }
    child
        .arg("run")
        .env("TUNNEL_TOKEN", token)
        .env_remove("T3CODE_DEV_AUTH_TOKEN")
        .env_remove("T3CODE_MCP_TOKEN")
        .env_remove("TUNNEL_TOKEN_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    child.spawn().context("Could not launch relay client")
}
enum Notice {
    Port(u16),
    Protocol(String),
    Rejected,
}
async fn monitor(reader: impl AsyncRead + Unpin, tx: mpsc::Sender<Notice>) {
    static PORT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"Starting metrics server on 127\.0\.0\.1:([0-9]+)/metrics").unwrap()
    });
    static PROTOCOL: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\bprotocol=(quic|http2|h2mux)\b").unwrap());
    let mut input = BufReader::new(reader);
    // Do not keep or log daemon output. It may contain the credential.
    loop {
        let mut line = Vec::new();
        if !matches!((&mut input).take(16*1024).read_until(b'\n',&mut line).await,Ok(n) if n>0) {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(port) = PORT
            .captures(&text)
            .and_then(|m| m[1].parse::<u16>().ok())
            .filter(|n| *n > 0)
        {
            let _ = tx.send(Notice::Port(port)).await;
        }
        if let Some(protocol) = PROTOCOL.captures(&text) {
            let _ = tx.send(Notice::Protocol(protocol[1].into())).await;
        }
        if text.contains("Unauthorized") || text.contains("unauthorized") {
            let _ = tx.try_send(Notice::Rejected);
        }
    }
}
fn same_origin(rule: &str, origin: &str) -> bool {
    let (Ok(a), Ok(b)) = (url::Url::parse(rule), url::Url::parse(origin)) else {
        return false;
    };
    a.scheme() == "http"
        && a.username().is_empty()
        && a.password().is_none()
        && a.path() == "/"
        && a.query().is_none()
        && a.fragment().is_none()
        && matches!(a.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        && a.port_or_known_default() == b.port_or_known_default()
}
fn hostname(config: &Value, origin: &str) -> Option<String> {
    for entry in config["config"]["ingress"].as_array()? {
        let Some(name) = entry["hostname"].as_str() else {
            continue;
        };
        if !same_origin(s(entry, "service"), origin)
            || name.is_empty()
            || name.len() > 253
            || !name.is_ascii()
            || !name.contains('.')
            || name.split('.').any(|part| {
                part.is_empty() || part.starts_with('-') || part.ends_with('-') || part.len() > 63
            })
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            || name.parse::<std::net::IpAddr>().is_ok()
        {
            return None;
        }
        return Some(name.to_ascii_lowercase());
    }
    None
}
async fn metrics(port: u16, origin: &str) -> Result<(u64, Option<String>)> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let read = |path: &'static str| {
        let request = client.get(format!("http://127.0.0.1:{port}/{path}"));
        async move { body(request.send().await?).await }
    };
    let (ready, config) = tokio::try_join!(read("ready"), read("config"))?;
    Ok((
        ready["readyConnections"].as_u64().unwrap_or(0),
        hostname(&config, origin),
    ))
}
fn running(host: &Host, pid: u32, ready: u64, name: Option<&str>, protocol: Option<&str>) -> Value {
    let value = json!({"status":"running","providerKind":"cloudflare_tunnel","pid":pid,"readyConnections":ready,"hostname":name,"protocol":protocol});
    host.connect.facts.send_if_modified(|row| {
        if *row == value {
            false
        } else {
            *row = value.clone();
            true
        }
    });
    value
}
async fn drive(
    host: &Shared,
    cancel: &CancellationToken,
    origin: &str,
    mut child: Child,
) -> Result<()> {
    let (send, mut notices) = mpsc::channel(32);
    let out = child.stdout.take().context("No relay output")?;
    let err = child.stderr.take().context("No relay status")?;
    tokio::spawn(monitor(out, send.clone()));
    tokio::spawn(monitor(err, send));
    let mut port = None;
    let mut protocol = None;
    let mut rejected = 0usize;
    let mut next = tokio::time::Instant::now();
    let mut ready_at = Instant::now();
    let mut connected = false;
    loop {
        tokio::select! {
            _=cancel.cancelled()=>{let _=child.kill().await;return Ok(());}
            _=child.wait()=>bail!("Relay stopped"),
            Some(event)=notices.recv()=>match event{
                Notice::Port(address)=>{port=Some(address);next=tokio::time::Instant::now();}
                Notice::Protocol(name)=>protocol=Some(name),
                Notice::Rejected=>{rejected+=1;ensure!(rejected<4,"Tunnel registration rejected");}
            },
            _=tokio::time::sleep_until(next)=>{
                let (connections,name)=if let Some(port)=port{metrics(port,origin).await.unwrap_or_default()}else{(0,None)};
                let active=connections>0&&name.is_some();
                if active{ready_at=Instant::now();rejected=0;}
                running(host,child.id().unwrap_or_default(),connections,name.as_deref(),protocol.as_deref());
                if active&&!connected{host.connect.inbox.notify_one();}
                connected=active;
                ensure!(ready_at.elapsed()<Duration::from_secs(180),"Relay did not register");
                next=tokio::time::Instant::now()+if active{Duration::from_secs(15)}else{Duration::from_secs(2)};
            }
        }
    }
}
pub(super) async fn start(host: &Shared, cfg: &Value) -> Result<Value> {
    crate::policy::require("connect")?;
    ensure!(
        cfg["confirmedOrigin"] == proof::local_origin(host)? && cfg["revoked"] != true,
        "Unconfirmed tunnel origin"
    );
    let token = required(&cfg["endpointRuntime"], "connectorToken")?.to_owned();
    let status = client::resolve(host, false).await?;
    let program = required(&status, "executablePath")
        .context("Install the relay client to start T3 Connect")?
        .to_string();
    let origin = host
        .connection_origin()
        .context("Start the T3 server first")?;
    let mut current = host.connect.task.lock().await;
    ensure!(current.is_none(), "Relay is already active");
    let stop = host.shutdown.child_token();
    let child = launch(&program, &token, false)?;
    let started = running(host, child.id().unwrap_or_default(), 0, None, None);
    let (host, cancel, base) = (host.clone(), stop.clone(), origin.clone());
    let task = tokio::spawn(async move {
        let mut child = child;
        let mut failures = 0u32;
        loop {
            let started = Instant::now();
            if drive(&host, &cancel, &base, child).await.is_ok() || cancel.is_cancelled() {
                break;
            }
            host.connect
                .facts
                .send_replace(json!({"status":"failed","reason":"connector_not_running"}));
            if started.elapsed() > Duration::from_secs(30) {
                failures = 0;
            }
            tokio::select! {_=cancel.cancelled()=>break,_=tokio::time::sleep(Duration::from_secs((1u64<<failures.min(6)).min(60)))=>{}}
            failures += 1;
            let http2 = failures >= 3 && std::env::var_os("TUNNEL_TRANSPORT_PROTOCOL").is_none();
            let Ok(new_child) = launch(&program, &token, http2) else {
                break;
            };
            child = new_child;
        }
        host.connect
            .facts
            .send_replace(json!({"status":"disabled"}));
    });
    *current = Some(Connector { origin, stop, task });
    Ok(started)
}
async fn reconcile(host: &Shared) -> Result<()> {
    let current = host.connection_origin();
    let keep = host
        .connect
        .task
        .lock()
        .await
        .as_ref()
        .is_some_and(|task| !task.task.is_finished() && Some(&task.origin) == current.as_ref());
    if keep {
        return Ok(());
    }
    if host.connect.task.lock().await.is_some() {
        stop(host).await;
    }
    if current.is_none() {
        return Ok(());
    }
    let mut cfg = config(host)?;
    if cfg.is_null() {
        return login::resume(host).await;
    }
    if cfg["revoked"] == true || !cfg["endpointRuntime"].is_object() {
        return Ok(());
    }
    if let Err(error) = register(host, &mut cfg).await {
        if error.to_string() == "Relay authorization rejected" {
            let _trust = host.connect.trust.lock().unwrap_or_else(|e| e.into_inner());
            cfg["revoked"] = json!(true);
            save(host, &cfg)?;
            host.auth.revoke_connect(host)?;
        }
        return Err(error);
    }
    save(host, &cfg)?;
    start(host, &cfg).await?;
    Ok(())
}
pub(crate) async fn service(host: Shared) {
    if !crate::policy::allowed("connect") {
        return;
    }
    tokio::join!(
        run(host.clone()),
        inbox(&host),
        activity::service(&host),
        enrollment::service(host.clone())
    );
}
// One notification per confirmed reconnect. No polling while offline.
async fn inbox(host: &Host) {
    loop {
        let notify = async {
            host.connect.inbox.notified().await;
            loop {
                tokio::select! {
                    _=host.connect.inbox.notified()=>continue,
                    _=tokio::time::sleep(Duration::from_secs(3))=>break,
                }
            }
            for retry in 0..4 {
                if retry != 0 {
                    tokio::time::sleep(Duration::from_secs(1 << retry)).await;
                }
                if host.connect.hostname().is_none() {
                    break;
                }
                let Ok(Some(prefs)) = host.database.record(STATE, OPTIONS) else {
                    break;
                };
                if prefs["holdWebhooksWhileOffline"] != true {
                    break;
                }
                let Ok(cfg) = config(host) else { break };
                if !cfg.is_object() || cfg["revoked"] == true {
                    break;
                }
                if let Ok(Ok(result)) = tokio::time::timeout(
                    Duration::from_secs(10),
                    relay(host, &cfg, "hooks/wake", Value::Null),
                )
                .await
                    && result["pending"].is_boolean()
                {
                    break;
                }
            }
        };
        tokio::select! {_=host.shutdown.cancelled()=>break,_=notify=>{}}
    }
}
async fn run(host: Shared) {
    let mut wait = 0u32;
    let mut changes = host.auth.changes.subscribe();
    let mut progress = host.connect.progress.subscribe();
    loop {
        let status = async {
            let _lock = host.connect.guard.lock().await;
            reconcile(&host).await
        };
        let retry = tokio::select! {_=host.shutdown.cancelled()=>break,r=status=>r.is_err()};
        wait = if retry { (wait + 1).min(6) } else { 0 };
        tokio::select! {
            _=host.shutdown.cancelled()=>break,
            _=changes.changed()=>{},
            _=progress.changed()=>{},
            _=tokio::time::sleep(Duration::from_secs(if retry{1<<wait}else{60}))=>{}
        }
    }
    stop(&host).await;
}
fn failed(reason: &str, text: &str, fix: &str) -> Value {
    json!({"status":"unreachable","cause":reason,"reason":text,"hint":null,"fix":fix,"checkedAt":crate::now()})
}
pub(super) async fn reachability(host: &Host) -> Result<Value> {
    let facts = host.connect.current();
    let report = if config(host)?.is_null() {
        failed(
            "not_linked",
            "This machine is not linked.",
            "Link T3 Connect.",
        )
    } else if facts["status"] != "running" {
        failed(
            "connector_not_running",
            "The tunnel is offline.",
            "Start the relay client.",
        )
    } else if let Some(hostname) = host.connect.hostname() {
        let url = format!("https://{hostname}/.well-known/t3/environment");
        match http_client(8)?.get(url).send().await {
            Ok(res) if res.status().is_success() => {
                let reply = body(res).await.unwrap_or_default();
                if reply["environmentId"] == host.database.environment {
                    json!({"status":"reachable","checkedAt":crate::now(),"readyConnections":facts["readyConnections"],"protocol":facts["protocol"]})
                } else {
                    failed(
                        "unexpected_response",
                        "Connect resolved to another service.",
                        "Confirm the host origin.",
                    )
                }
            }
            Ok(res) if res.status().as_u16() == 502 => failed(
                "origin_unreachable",
                "Origin is offline.",
                "Check the local T3 server port.",
            ),
            Err(e) if e.is_timeout() => failed(
                "timeout",
                "Connect did not respond.",
                "Check the network and try again.",
            ),
            _ => failed(
                "edge_unreachable",
                "The public hostname did not answer.",
                "Check the connector and network.",
            ),
        }
    } else {
        failed(
            "connector_not_ready",
            "Waiting for tunnel registration.",
            "Check the origin and tunnel token.",
        )
    };
    host.connect.reachable.send_replace(report.clone());
    Ok(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tunnel_must_match_the_local_host() {
        let rule = |name: &str, service: &str| {
            hostname(
                &json!({"config":{"ingress":[{"service":service,"hostname":name}]}}),
                "http://127.0.0.1:4100",
            )
        };
        assert_eq!(
            rule("sub.test", "http://localhost:4100").as_deref(),
            Some("sub.test")
        );
        for (name, addr) in [
            ("sub.test", "http://127.0.0.1:4266"),
            ("sub.test", "http://other.test:4100"),
            ("*", "http://127.0.0.1:4100"),
            ("other.test/x", "http://localhost:4100"),
        ] {
            assert!(rule(name, addr).is_none());
        }
    }
}
