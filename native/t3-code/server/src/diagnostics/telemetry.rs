//! OTLP/HTTP JSON. Only export operation names from the contract, timing
//! and outcomes. Credentials, project paths, errors and prompts stay local.
use super::*;
use crate::{Shared, auth::Session, config::providers, vault};
use axum::{Extension, body::Bytes, extract::State, http::StatusCode};
use reqwest::{Client, redirect::Policy};
use rusqlite::Connection;
use std::time::Duration;
use url::Url;

const SIGNALS: [(&str, &str, &str); 3] = [
    ("traces", "otlpTraces", "resourceSpans"),
    ("metrics", "otlpMetrics", "resourceMetrics"),
    ("logs", "otlpLogs", "resourceLogs"),
];
fn parse(raw: &str) -> Result<Url> {
    ensure!(
        raw.len() <= 8192 && !raw.chars().any(char::is_control),
        "Invalid OTLP URL"
    );
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!("Invalid OTLP URL"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "OTLP requires an HTTP or HTTPS URL without user information or fragments"
    );
    Ok(url)
}
fn display(url: &Url) -> String {
    let mut redacted = url.clone();
    if url.query().is_some() {
        redacted
            .query_pairs_mut()
            .clear()
            .extend_pairs(url.query_pairs().map(|(name, _)| (name, "<redacted>")));
    }
    redacted.to_string()
}

pub(crate) fn protect(
    host: &Host,
    db: &Connection,
    settings: &mut Value,
    previous: &Value,
) -> Result<()> {
    let cfg = &mut settings["observability"];
    ensure!(cfg.is_object(), "Invalid observability settings");
    for (_, base, _) in SIGNALS {
        let name = format!("{base}Url");
        let raw = cfg[&name].as_str().unwrap_or_default().trim();
        if raw == previous["observability"][&name] && !raw.is_empty() {
            continue;
        }
        if raw.is_empty() {
            vault::remove(db, base)?;
            cfg[&name] = json!("");
        } else {
            let url = parse(raw)?;
            vault::set(host, db, base, url.as_str())?;
            cfg[&name] = json!(display(&url));
        }
    }
    Ok(())
}
fn url(host: &Host, base: &str, candidate: Option<&str>) -> Result<Option<Url>> {
    crate::policy::require("telemetry")?;
    host.database.read(|db| {
        let cfg = providers::stored(db)?;
        let saved = cfg["observability"][format!("{base}Url")]
            .as_str()
            .unwrap_or_default();
        if let Some(raw) = candidate.filter(|v| *v != saved) {
            return Ok(Some(parse(raw)?));
        }
        if saved.is_empty() {
            return Ok(None);
        }
        let stored = vault::get(host, db, base)?;
        Ok(Some(parse(stored.as_deref().unwrap_or(saved))?))
    })
}
pub(crate) fn config(host: &Host, settings: &Value) -> Value {
    let mut cfg = json!({"logsDirectoryPath":host.state.join("logs"),"localTracingEnabled":crate::policy::allowed("telemetry"),
        "browserTraceUpload":{"gzip":false,"sampleRoutineSpans":crate::policy::allowed("telemetry")}});
    for (_, base, _) in SIGNALS {
        let key = format!("{base}Url");
        let target = settings["observability"][&key]
            .as_str()
            .filter(|v| !v.is_empty());
        if let Some(url) = target {
            cfg[&key] = json!(url);
            cfg[format!("{base}Source")] = json!("settings");
        }
        cfg[format!("{base}Enabled")] = json!(target.is_some());
    }
    cfg
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(Policy::none())
        .build()?)
}

pub(crate) async fn check(host: &Host, input: &Value) -> Value {
    let attempt = async {
        let (_, base, field) = SIGNALS
            .into_iter()
            .find(|(name, _, _)| input["signal"] == *name)
            .context("Unknown signal")?;
        let target = url(host, base, Some(required(input, "url")?))?.context("Missing URL")?;
        let start = Instant::now();
        let result = client()?
            .post(target)
            .json(&json!({(field):[]}))
            .send()
            .await;
        Ok::<_, anyhow::Error>(match result {
            Ok(response) if response.status().is_success() => {
                json!({"_tag":"Accepted","latencyMs":start.elapsed().as_millis()})
            }
            Ok(response) => json!({"_tag":"Rejected","status":response.status().as_u16()}),
            Err(error) => json!({"_tag":"Unreachable","timedOut":error.is_timeout()}),
        })
    };
    attempt
        .await
        .unwrap_or_else(|_| json!({"_tag":"Unreachable","timedOut":false}))
}

fn nanos(timestamp: &str) -> i64 {
    DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .and_then(|t| t.timestamp_nanos_opt())
        .unwrap_or_default()
}
fn traces(batch: &[Span]) -> Value {
    let spans=batch.iter().map(|row|{
        let end=nanos(&row.at);
        let start=end.saturating_sub((row.elapsed*1e6) as i64);
        json!({"name":row.method,"traceId":uuid::Uuid::new_v4().simple().to_string(),
            "spanId":&uuid::Uuid::new_v4().simple().to_string()[..16],"kind":2,
            "startTimeUnixNano":start.to_string(),"endTimeUnixNano":end.to_string(),"status":{"code":if row.failed{2}else{1}}})
    }).collect::<Vec<_>>();
    json!({"spans":spans})
}
fn metrics(batch: &[Span]) -> Value {
    let mut counts = BTreeMap::new();
    for row in batch {
        *counts.entry((&row.method, row.failed)).or_insert(0usize) += 1;
    }
    let start = batch
        .first()
        .map(|s| nanos(&s.at) - (s.elapsed * 1e6) as i64);
    let end = Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_default()
        .to_string();
    let points = counts
        .iter()
        .map(|((name, error), value)| {
            json!({"startTimeUnixNano":start.unwrap_or_default().to_string(),
        "timeUnixNano":end,"attributes":[{"key":"rpc.method","value":{"stringValue":name}},
            {"key":"error","value":{"boolValue":error}}],"asInt":value.to_string()})
        })
        .collect::<Vec<_>>();
    json!({"metrics":[{"name":"rpc.server.requests","unit":"{request}","sum":{"dataPoints":points,"aggregationTemporality":1,"isMonotonic":true}}]})
}
fn logs(batch: &[Span]) -> Value {
    let entries=batch.iter().map(|row|json!({"timeUnixNano":nanos(&row.at).to_string(),"severityNumber":if row.failed{17}else{9},
        "body":{"stringValue":row.method},"attributes":[{"key":"duration_ms","value":{"doubleValue":row.elapsed}}]})).collect::<Vec<_>>();
    json!({"logRecords":entries})
}

async fn export(host: &Host, http: &Client, batch: &[Span]) {
    let resource = json!({"attributes":[{"key":"service.name","value":{"stringValue":"t3-server"}},
        {"key":"service.version","value":{"stringValue":crate::WIRE["version"]}}]});
    let posts = SIGNALS.into_iter().filter_map(|(signal, base, field)| {
        let target = url(host, base, None).ok()??;
        let (key, mut values) = match signal {
            "traces" => ("scopeSpans", traces(batch)),
            "metrics" => ("scopeMetrics", metrics(batch)),
            _ => ("scopeLogs", logs(batch)),
        };
        values["scope"] = json!({"name":"t3.rpc"});
        let body = json!({(field):[{"resource":resource,(key):[values]}]});
        Some(http.post(target).json(&body).send())
    });
    futures_util::future::join_all(posts).await;
}

pub(crate) async fn service(host: Shared) {
    if !crate::policy::allowed("telemetry") {
        return;
    }
    let Ok(http) = client() else { return };
    let mut clock = tokio::time::interval(Duration::from_secs(5));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut config = host.database.config_changes.subscribe();
    let mut last = 0;
    loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            Ok(())=config.changed()=>{last=host.diagnostics.serial.load(std::sync::atomic::Ordering::Relaxed);}
            _=clock.tick()=>{
                let batch=host.diagnostics.spans.lock().ok().map(|rows|{
                    rows.iter().filter(|s|s.serial>last).take(512).cloned().collect::<Vec<_>>()
                }).unwrap_or_default();
                if let Some(row)=batch.last(){
                    last=row.serial;
                    tokio::select!{
                        _=host.shutdown.cancelled()=>break,
                        _=export(&host,&http,&batch)=>{}
                    }
                }
            }
        }
    }
}

/// A client can report its timing but never inject arbitrary log messages,
/// resource attributes, baggage or task metadata into the host's export.
pub(crate) async fn ingest(
    State(host): State<Shared>,
    session: Option<Extension<Session>>,
    body: Bytes,
) -> StatusCode {
    let Some(Extension(session)) = session else {
        return StatusCode::UNAUTHORIZED;
    };
    if !crate::policy::allowed("telemetry") || !session.permits("orchestration:read") {
        return StatusCode::FORBIDDEN;
    }
    let Ok(input) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    let rows = |v: &Value, key: &str| {
        v[key]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut remaining = 256;
    for resource in rows(&input, "resourceSpans") {
        for scope in rows(&resource, "scopeSpans") {
            for span in rows(&scope, "spans") {
                let read = |key: &str| {
                    span[key]
                        .as_str()
                        .and_then(|v| v.parse::<u64>().ok())
                        .or_else(|| span[key].as_u64())
                };
                let (Some(start), Some(end)) = (read("startTimeUnixNano"), read("endTimeUnixNano"))
                else {
                    continue;
                };
                let elapsed =
                    Duration::from_nanos(end.saturating_sub(start).min(3_600_000_000_000));
                if let Some(at) = Instant::now().checked_sub(elapsed) {
                    host.diagnostics
                        .span("browser.span", at, span["status"]["code"] == 2);
                }
                remaining -= 1;
                if remaining == 0 {
                    return StatusCode::NO_CONTENT;
                }
            }
        }
    }
    StatusCode::NO_CONTENT
}
