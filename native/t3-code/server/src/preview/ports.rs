//! Inspect the OS listener table. There is no port sweep. Only explicit
//! loopback URLs supplied by the user receive a connection probe.
use super::*;
use std::{collections::BTreeMap, process::Command};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

fn local(text: &str) -> Option<u16> {
    let (addr, port) = text.trim().trim_end_matches(" (LISTEN)").rsplit_once(':')?;
    if !matches!(
        addr,
        "*" | "0.0.0.0" | "127.0.0.1" | "[::]" | "[::1]" | "::" | "::1" | "localhost"
    ) {
        return None;
    }
    port.parse::<u16>().ok().filter(|p| *p > 0)
}
#[cfg(unix)]
fn listeners() -> BTreeMap<u16, u32> {
    let mut ports = BTreeMap::new();
    let mut cmd = Command::new(if std::path::Path::new("/usr/sbin/lsof").is_file() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    });
    let out = crate::process::output(
        cmd.args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"]),
        &[],
        &[0, 1],
        3,
        4 * 1024 * 1024,
        "Local listeners",
    );
    if let Ok(data) = out {
        let mut pid = 0;
        for line in String::from_utf8_lossy(&data).lines() {
            if let Some(num) = line.strip_prefix('p') {
                pid = num.parse().unwrap_or(0);
            }
            if pid > 1
                && let Some(port) = line.strip_prefix('n').and_then(local)
            {
                ports.insert(port, pid);
            }
        }
    }
    #[cfg(target_os = "linux")]
    if ports.is_empty() {
        let out = crate::process::output(
            Command::new("ss").args(["-ltpnH"]),
            &[],
            &[0],
            3,
            4 * 1024 * 1024,
            "Local listeners",
        );
        if let Ok(data) = out {
            for line in String::from_utf8_lossy(&data).lines() {
                let Some(port) = line.split_whitespace().nth(3).and_then(local) else {
                    continue;
                };
                let pid = line
                    .split_once("pid=")
                    .and_then(|(_, v)| v.split(',').next()?.parse().ok())
                    .unwrap_or(0);
                ports.insert(port, pid);
            }
        }
    }
    ports
}
#[cfg(windows)]
fn listeners() -> BTreeMap<u16, u32> {
    let mut ports = BTreeMap::new();
    if let Ok(data) = crate::process::output(
        Command::new("netstat").args(["-ano", "-p", "tcp"]),
        &[],
        &[0],
        3,
        4 * 1024 * 1024,
        "Local listeners",
    ) {
        for line in String::from_utf8_lossy(&data)
            .lines()
            .filter(|v| v.contains("LISTENING"))
        {
            if let Some(port) = line.split_whitespace().nth(1).and_then(local)
                && let Some(pid) = line.split_whitespace().last().and_then(|s| s.parse().ok())
            {
                ports.insert(port, pid);
            }
        }
    }
    ports
}
fn inspect(host: &Host, stop: Option<(u16, u32)>) -> Result<BTreeMap<u16, Value>> {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let terminals = host.terminals.roots();
    let mut rows = BTreeMap::new();
    for (port, pid) in listeners() {
        if pid == std::process::id() || stop.is_some_and(|pair| pair != (port, pid)) {
            continue;
        }
        let process = system.process(Pid::from_u32(pid));
        let mut current = pid;
        let mut terminal = Value::Null;
        let mut ours = false;
        for _ in 0..64 {
            if let Some(t) = terminals.get(&current) {
                terminal = t.clone();
                ours = true;
                break;
            }
            if current == std::process::id() {
                ours = true;
                break;
            }
            let Some(parent) = system
                .process(Pid::from_u32(current))
                .and_then(|p| p.parent())
            else {
                break;
            };
            current = parent.as_u32();
        }
        if stop.is_some() {
            let p = process.context("not-found")?;
            ensure!(
                ours && pid > 1 && !terminals.contains_key(&pid) && terminal.is_object(),
                "shared-group"
            );
            ensure!(
                p.kill_with(sysinfo::Signal::Term).context("unsupported")?,
                "signal-failed"
            );
            return Ok(rows);
        }
        let name = process
            .map(|p| p.name().to_string_lossy())
            .filter(|v| !v.trim().is_empty());
        if !ours
            && !matches!(
                name.as_deref(),
                Some(
                    "node"
                        | "node.exe"
                        | "deno"
                        | "bun"
                        | "ruby"
                        | "Python"
                        | "python"
                        | "python3"
                        | "vite"
                        | "php"
                        | "java"
                        | "dotnet"
                        | "cargo"
                )
            )
        {
            continue;
        }
        rows.insert(
            port,
            json!({"host":"localhost","port":port,"url":format!("http://localhost:{port}"),
            "processName":name,"pid":(pid>1).then_some(pid),"terminal":terminal}),
        );
    }
    ensure!(stop.is_none(), "not-found");
    Ok(rows)
}
async fn probe(raw: String) -> Option<(u16, String)> {
    let url = Url::parse(&raw).ok()?;
    if !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let port = url.port_or_known_default()?;
    let addr = if url.host_str() == Some("[::1]") {
        "::1"
    } else {
        "127.0.0.1"
    };
    let stream = tokio::time::timeout(
        Duration::from_millis(450),
        tokio::net::TcpStream::connect((addr, port)),
    )
    .await
    .ok()?
    .ok()?;
    drop(stream);
    Some((port, raw))
}
pub(super) async fn request(
    host: &Shared,
    method: &str,
    input: &Value,
    stream: Option<&Stream>,
) -> Result<Value> {
    let stop = if method == "preview.stopLocalServer" {
        Some((
            input["port"]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .context("not-found")?,
            input["pid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("not-found")?,
        ))
    } else {
        None
    };
    let mut tick = tokio::time::interval(Duration::from_secs(4));
    let mut last = Value::Null;
    loop {
        tick.tick().await;
        let host = host.clone();
        let mut found = tokio::task::spawn_blocking(move || inspect(&host, stop)).await??;
        if stop.is_some() {
            return Ok(Value::Null);
        }
        let urls = rows(input, "configuredUrls")
            .iter()
            .take(32)
            .filter_map(Value::as_str)
            .map(|u| probe(u.to_owned()))
            .collect::<Vec<_>>();
        for (port, url) in futures_util::future::join_all(urls)
            .await
            .into_iter()
            .flatten()
        {
            let row=found.entry(port).or_insert_with(||json!({"host":"localhost","port":port,"processName":null,"pid":null,"terminal":null}));
            row["url"] = json!(url);
        }
        let servers = Value::Array(found.into_values().collect());
        let reply = json!({"servers":servers,"scannedAt":now(),"configuredUrlProbing":true});
        if let Some(stream) = stream {
            if last != servers {
                stream.one(reply).await?;
                last = servers;
            }
        } else {
            return Ok(reply);
        }
    }
}
