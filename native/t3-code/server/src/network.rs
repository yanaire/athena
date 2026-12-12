//! Additional, explicitly requested host origins. Standalone servers keep their
//! private loopback socket. Each LAN socket accepts just its own authority.
//! Tailscale Serve is configured only by the local owner and never displaces
//! a mapping belonging to another service.
use crate::{Host, Shared};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr},
    process::Stdio,
    sync::RwLock,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpSocket},
    process::Command,
};

mod managed;

pub(crate) fn check_listener(request: Option<Ipv4Addr>) -> Result<()> {
    let kind = if request.is_some_and(|ip| !ip.is_loopback()) {
        "remote"
    } else {
        "local-browser"
    };
    crate::policy::check_client(kind)
}

/// Reserve the selected port without listening. A stale forwarding rule can
/// reach a private socket, so check that port before accepting connections.
pub(crate) async fn loopback(port: u16) -> Result<TcpListener> {
    const UNAVAILABLE: &str =
        "Cannot bind the localhost port. Check for another T3 Code window using this profile.";
    if crate::policy::client("remote") {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .context(UNAVAILABLE);
    }
    let socket = TcpSocket::new_v4()?;
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket
        .bind((Ipv4Addr::LOCALHOST, port).into())
        .context(UNAVAILABLE)?;
    managed::check_serve(socket.local_addr()?.port()).await?;
    Ok(socket.listen(1024)?)
}

#[derive(Default)]
pub(crate) struct Network {
    pub lan: Vec<String>,
    serve: RwLock<Option<(String, String)>>,
    configure: tokio::sync::Mutex<()>,
}

fn private(ip: Ipv4Addr) -> bool {
    ip.is_private() && !ip.is_loopback() && !ip.is_link_local()
}
pub(crate) async fn listeners(
    request: Option<Ipv4Addr>,
    port: u16,
) -> Result<Vec<(String, TcpListener)>> {
    let Some(request) = request else {
        return Ok(vec![]);
    };
    if request.is_loopback() {
        ensure!(
            request == Ipv4Addr::LOCALHOST,
            "Choose 127.0.0.1 for loopback"
        );
        return Ok(vec![]);
    }
    crate::policy::check_client("remote")?;
    let mut addresses = BTreeSet::new();
    if request.is_unspecified() {
        for (_, nic) in &sysinfo::Networks::new_with_refreshed_list() {
            for net in nic.ip_networks() {
                if let IpAddr::V4(ip) = net.addr
                    && private(ip)
                {
                    addresses.insert(ip);
                }
            }
        }
    } else {
        ensure!(
            private(request),
            "Use a private IPv4 address for LAN access"
        );
        addresses.insert(request);
    }
    ensure!(
        !addresses.is_empty(),
        "No private IPv4 interface found. Start without --lan for loopback only."
    );
    let mut result = vec![];
    for address in addresses {
        let socket = TcpListener::bind((address, port))
            .await
            .with_context(|| format!("Cannot bind {address}:{port}"))?;
        result.push((format!("http://{address}:{port}"), socket));
    }
    Ok(result)
}

async fn tailscale(args: &[&str]) -> Result<Vec<u8>> {
    async fn collect(stream: impl tokio::io::AsyncRead + Unpin, limit: u64) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        stream.take(limit + 1).read_to_end(&mut data).await?;
        ensure!(
            data.len() as u64 <= limit,
            "Tailscale returned too much data"
        );
        Ok(data)
    }
    let operation = async {
        let audit = args == ["serve", "status", "--json"] && !crate::policy::client("remote");
        let mut process = Command::new("tailscale")
            .args(args)
            .stdin(Stdio::null())
            .stderr(if audit { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Install Tailscale and sign in first")?;
        let output = collect(
            process.stdout.take().context("Missing Tailscale output")?,
            4 * 1024 * 1024,
        );
        let (bytes, diagnostic) = if let Some(error) = process.stderr.take() {
            tokio::try_join!(output, collect(error, 16 * 1024))?
        } else {
            (output.await?, Vec::new())
        };
        let success = process.wait().await?.success();
        if !success && audit && managed::offline(&diagnostic) {
            return Ok(b"null".to_vec());
        }
        ensure!(
            success,
            "Tailscale is not ready or Serve is unavailable with the current permissions"
        );
        Ok(bytes)
    };
    tokio::time::timeout(Duration::from_secs(12), operation)
        .await
        .context("Tailscale timed out")?
}
fn dns(status: &Value) -> Result<String> {
    ensure!(
        status["BackendState"].is_null() || status["BackendState"] == "Running",
        "Sign in to Tailscale first"
    );
    if let Some(caps) = status["Self"]["CapMap"].as_object() {
        ensure!(
            caps.contains_key("https"),
            "Enable HTTPS certificates for Tailscale Serve"
        );
    }
    let host = status["Self"]["DNSName"]
        .as_str()
        .context("Tailscale MagicDNS unavailable")?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    ensure!(
        host.len() <= 253
            && host.contains('.')
            && host.split('.').all(|s| !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "Invalid Tailscale DNS name"
    );
    Ok(host)
}
fn port_is(key: &str, port: u16) -> bool {
    key.rsplit_once(':')
        .is_some_and(|(_, s)| s.parse::<u16>() == Ok(port))
}
/// Accept only an exact HTTP root target on our loopback socket. Do not
/// overwrite a different HTTP path, TCP forward or public Funnel.
fn serves(config: &Value, hostname: &str, port: u16, origin: &str) -> Result<bool> {
    if config.is_null() {
        return Ok(false);
    }
    ensure!(
        config.is_object(),
        "Unexpected Tailscale Serve configuration"
    );
    for key in ["TCP", "Web", "AllowFunnel"] {
        ensure!(
            config[key].is_null() || config[key].is_object(),
            "Unexpected Tailscale Serve configuration"
        );
    }
    let tcp = &config["TCP"][port.to_string()];
    ensure!(
        tcp.is_null() || tcp["HTTPS"] == true && tcp.get("TCPForward").is_none(),
        "Tailscale port {port} is in use"
    );
    for (name, enabled) in config["AllowFunnel"].as_object().into_iter().flatten() {
        ensure!(
            !port_is(name, port) || enabled == false,
            "Refusing a public Tailscale Funnel route"
        );
    }
    let mut found = false;
    for (name, site) in config["Web"].as_object().into_iter().flatten() {
        if !port_is(name, port) {
            continue;
        }
        let handlers = site["Handlers"]
            .as_object()
            .context("Unexpected Tailscale Serve handlers")?;
        if let Some(root) = handlers.get("/") {
            let proxy = root["Proxy"].as_str().unwrap_or("").trim_end_matches('/');
            let target = if proxy.parse::<u16>().is_ok() {
                format!("http://127.0.0.1:{proxy}")
            } else if !proxy.contains("://") {
                format!("http://{proxy}")
            } else {
                proxy.to_owned()
            };
            ensure!(
                name == &format!("{hostname}:{port}") && target == origin,
                "Tailscale Serve port {port} has another root handler"
            );
            found = true;
        }
    }
    Ok(found)
}
async fn status() -> Result<Value> {
    let data = tailscale(&["serve", "status", "--json"]).await?;
    serde_json::from_slice(&data).context("Cannot read Tailscale Serve status")
}

impl Network {
    pub fn matching(&self, origin: &str, header: &str) -> Option<String> {
        let entry = self.serve.read().ok()?;
        let (local, authority) = entry.as_ref()?;
        (local == origin && authority == header).then(|| authority.clone())
    }
    async fn serve(&self, host: &Host, origin: &str, port: u16, create: bool) -> Result<String> {
        crate::policy::check_client("remote")?;
        let _guard = self.configure.lock().await;
        ensure!(
            port != 0 && origin.starts_with("http://127.0.0.1:"),
            "Start the local T3 host first"
        );
        let hostname = dns(&serde_json::from_slice(
            &tailscale(&["status", "--json"]).await?,
        )?)?;
        let authority = if port == 443 {
            hostname.clone()
        } else {
            format!("{hostname}:{port}")
        };
        let state = status().await?;
        if !serves(&state, &hostname, port, origin)? {
            ensure!(create, "The Tailscale mapping has been removed");
            tailscale(&["serve", "--bg", &format!("--https={port}"), origin]).await?;
            let mut verified = false;
            for _ in 0..6 {
                if serves(&status().await?, &hostname, port, origin)? {
                    verified = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(260)).await;
            }
            ensure!(verified, "Tailscale did not confirm the new mapping");
        }
        ensure!(
            host.connection_origin().as_deref() == Some(origin),
            "Host origin changed"
        );
        *self
            .serve
            .write()
            .map_err(|_| anyhow::anyhow!("Tailscale configuration busy"))? =
            Some((origin.into(), authority.clone()));
        if create {
            host.database
                .put("network", "serve", &json!({"origin":origin,"port":port}))?;
        }
        Ok(format!("https://{authority}"))
    }
}
pub(crate) fn restore(host: &Shared) {
    if !crate::policy::client("remote") {
        return;
    }
    let Some(origin) = host.connection_origin() else {
        return;
    };
    let Ok(Some(entry)) = host.database.record("network", "serve") else {
        return;
    };
    if entry["origin"] != origin {
        return;
    }
    let Some(port) = entry["port"].as_u64().and_then(|n| u16::try_from(n).ok()) else {
        return;
    };
    let host = host.clone();
    tokio::spawn(async move {
        tokio::select! {
            _=host.shutdown.cancelled()=>{},
            _=host.network.serve(&host,&origin,port,false)=>{}
        }
    });
}
pub(crate) async fn pair(host: &Host, input: &Value) -> Result<Value> {
    crate::policy::check_client("remote")?;
    let local = host
        .connection_origin()
        .context("Start the server in Settings or run t3 serve before pairing")?;
    let mut result = host.auth.action(host, None, "pairing-token", input)?;
    let choice = async {
        if let Some(port) = input.get("tailscalePort") {
            let Some(port) = port.as_u64().and_then(|v| u16::try_from(v).ok()) else {
                bail!("Invalid Tailscale port")
            };
            return Ok((
                "tailscale",
                host.network.serve(host, &local, port, true).await?,
            ));
        }
        if input["local"] != true
            && let Some(url) = host.network.lan.first()
        {
            return Ok(("lan", url.clone()));
        }
        Ok(("local", local))
    }
    .await;
    let (network, origin) = match choice {
        Ok(choice) => choice,
        Err(err) => {
            let _ = host.auth.action(
                host,
                None,
                "pairing-links/revoke",
                &json!({"id":result["id"]}),
            );
            return Err(err);
        }
    };
    let code = result["credential"]
        .as_str()
        .context("Pairing code unavailable")?;
    result["pairingUrl"] = json!(format!("{origin}/pair#token={code}"));
    result["network"] = json!(network);
    result["origin"] = json!(origin);
    result["serverLabel"] = host.environment()["label"].clone();
    Ok(result)
}
