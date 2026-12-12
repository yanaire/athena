//! Linked environments. Link records contain routing and display data only.
//! Authenticate each address against the stored environment before a bearer
//! or a one-use code travels to it. Never follow an HTTP redirect.
use crate::{
    Host, Shared,
    auth::{self, Session},
    db::records,
    events, flag, now, required, timestamp, vault,
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{StreamExt, stream};
use reqwest::{Client, StatusCode, redirect::Policy};
use serde_json::{Value, json};
use std::{fmt, time::Duration};
use time::OffsetDateTime;
use url::Url;

mod git;
pub(crate) mod import;
mod managed;
mod routes;
pub(crate) use routes::routes;
mod cards;
pub(crate) mod delegate;
pub(crate) mod handoff;
mod oauth;
mod relay;
pub(crate) mod tools;
pub(crate) use cards::{ask, cancel_pending};
pub(crate) use oauth::unlink;

const LINKS: &str = "peer-links";
const TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RESPONSE: usize = 32 * 1024 * 1024;
fn s<'a>(data: &'a Value, key: &str) -> &'a str {
    data[key].as_str().unwrap_or_default()
}
fn rows<'a>(data: &'a Value, key: &str) -> &'a [Value] {
    data[key].as_array().map_or(&[], Vec::as_slice)
}
fn key(id: &str) -> String {
    format!("peer:{}", crate::digest(id))
}
fn active(link: &Value) -> bool {
    crate::schedule::clock::date(s(link, "expiresAt")).is_ok_and(|d| d > chrono::Utc::now())
}

#[derive(Debug)]
struct Problem {
    reason: &'static str,
    message: String,
    answered: Option<String>,
    label: Option<String>,
}
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Problem {}
fn problem(reason: &'static str, message: &str) -> Problem {
    Problem {
        reason,
        message: message.into(),
        answered: None,
        label: None,
    }
}
fn unreachable() -> Problem {
    problem(
        "unreachable",
        "Could not reach the linked environment. Check its address and connection.",
    )
}
fn incompatible() -> Problem {
    problem(
        "incompatible",
        "This environment does not support the requested operation.",
    )
}
fn disabled() -> Problem {
    if let Some(policy) = crate::policy::active()
        && policy.document["settings"]["linkedEnvironmentsEnabled"]["locked"] == true
        && policy.document["settings"]["linkedEnvironmentsEnabled"]["value"] == false
    {
        return problem("disabled", &policy.denied("linked environments"));
    }
    problem(
        "disabled",
        "Enable linked environments in Settings to continue.",
    )
}
fn unknown() -> Problem {
    problem("unknown_link", "No link is saved for this environment.")
}
fn expired() -> Problem {
    problem("expired", "The link has expired. Pair again.")
}
fn rejected() -> Problem {
    problem("rejected", "The environment no longer accepts this link.")
}
fn storage() -> Problem {
    problem("storage", "Could not read or save this link.")
}
pub(crate) fn failure(method: &str, error: &anyhow::Error) -> Value {
    let detail = error.downcast_ref::<Problem>();
    let reason = detail.map_or("storage", |e| e.reason);
    let message = detail.map_or_else(|| error.to_string(), |e| e.message.clone());
    if matches!(
        method,
        "peerLinks.subscribeThread" | "peerLinks.threadHistoryPage" | "peerLinks.threadItem"
    ) {
        let why = match reason {
            "unknown_link" | "disabled" | "expired" | "rejected" | "thread_not_found"
            | "incompatible" => reason,
            "not_a_t3_environment" => "incompatible",
            _ => "unreachable",
        };
        return json!({"_tag":"PeerLinkThreadReadError","reason":why,"message":message,"label":detail.and_then(|e|e.label.as_ref())});
    }
    if method == "peerLinks.answerRequest" {
        return json!({"_tag":"PeerLinkRequestError","reason":match reason{"not_found"|"already_answered"|"load_failed"=>reason,_=>"record_failed"}});
    }
    if method.starts_with("threadHandoff.") {
        return json!({"_tag":"ThreadHandoffError","reason":match reason{"not_found"|"refused"|"project_required"=>reason,_=>"failed"},"message":message});
    }
    let mut body = json!({"_tag":"PeerLinkError","reason":if reason=="rejected"{"pairing_rejected"}else{reason},"message":message});
    if let Some(label) = detail.and_then(|e| e.answered.as_ref()) {
        body["answeredAs"] = json!(label);
    }
    body
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .build()?)
}
fn origin(raw: &str) -> Result<String> {
    let invalid = || {
        problem(
            "unreachable",
            "Use an HTTPS, loopback or Tailscale address without embedded credentials.",
        )
    };
    let url = Url::parse(raw.trim()).map_err(|_| invalid())?;
    let trusted_http = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0]
        }
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".ts.net"),
        None => false,
    };
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && (url.scheme() == "https" || url.scheme() == "http" && trusted_http),
        invalid()
    );
    Ok(url.origin().ascii_serialization())
}
async fn probe(client: &Client, base: &str) -> Result<Value> {
    let response = client
        .get(format!("{base}/.well-known/t3/environment"))
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|_| unreachable())?;
    let invalid = || {
        problem(
            "not_a_t3_environment",
            "The address did not identify a T3 Code environment.",
        )
    };
    ensure!(response.status().is_success(), invalid());
    let peer = events::json(response, 256 * 1024)
        .await
        .map_err(|_| invalid())?;
    ensure!(
        ["environmentId", "label", "serverVersion"]
            .iter()
            .all(|k| peer[*k].as_str().is_some_and(|s| !s.trim().is_empty()
                && s.len() <= 512
                && !s.contains(char::is_control)))
            && peer["capabilities"].is_object(),
        invalid()
    );
    Ok(peer)
}
fn capable(desc: &Value) -> bool {
    desc["capabilities"]["mcpModeLimitHeader"] == true && desc["capabilities"]["linkFence"] == true
}
async fn find(
    client: &Client,
    bases: &[String],
    expected: Option<&str>,
) -> Result<(Value, Vec<String>)> {
    let mut found = None::<Value>;
    let mut origins = vec![];
    let mut failure = None;
    // Preserve the user's address order even if an alternate responds sooner.
    let mut probes = Vec::new();
    for base in bases {
        probes.push(probe(client, base));
    }
    for (base, answer) in bases
        .iter()
        .zip(futures_util::future::join_all(probes).await)
    {
        match answer {
            Ok(peer) => {
                let expected = expected.or_else(|| found.as_ref().map(|p| s(p, "environmentId")));
                if expected.is_some_and(|id| peer["environmentId"] != id) {
                    let mut mismatch = problem(
                        "not_a_t3_environment",
                        "A different T3 Code environment answered. Verify the address.",
                    );
                    mismatch.answered = Some(s(&peer, "label").into());
                    failure = Some(mismatch.into());
                    continue;
                }
                if !capable(&peer) {
                    failure = Some(incompatible().into());
                    continue;
                }
                if !origins.contains(base) {
                    origins.push(base.clone());
                }
                found.get_or_insert(peer);
            }
            Err(err) => {
                failure.get_or_insert(err);
            }
        }
    }
    found
        .map(|peer| (peer, origins))
        .ok_or_else(|| failure.unwrap_or_else(|| unreachable().into()))
}
fn addresses(link: &Value) -> Vec<String> {
    rows(link, "urls")
        .iter()
        .filter_map(|v| origin(v.as_str()?).ok())
        .take(8)
        .collect()
}
struct Remote {
    client: Client,
    base: String,
    descriptor: Value,
    link: Value,
    token: String,
}

impl Remote {
    fn record(&self, host: &Host, headers: &reqwest::header::HeaderMap) -> Result<()> {
        let id = required(&self.link, "environmentId")?;
        let expires = headers
            .get("t3-link-expires-at")
            .and_then(|v| v.to_str().ok())
            .filter(|s| crate::schedule::clock::date(s).is_ok());
        host.database.edit_records(|db| {
            let mut current = records::read(db, LINKS, id)?.context("Link removed")?;
            ensure!(
                current["linkedAt"] == self.link["linkedAt"] && active(&current),
                "Link changed"
            );
            if let Some(exp) = expires {
                current["expiresAt"] = json!(exp);
            }
            current["lastReachedAt"] = json!(now());
            current["lastError"] = Value::Null;
            current["label"] = self.descriptor["label"].clone();
            records::put(db, LINKS, id, &current)
        })
    }
    fn check(&self, host: &Host) -> Result<()> {
        ensure!(host.links_enabled(), disabled());
        let current = stored(host, required(&self.link, "environmentId")?)?;
        ensure!(current["linkedAt"] == self.link["linkedAt"], unknown());
        ensure!(active(&current), expired());
        Ok(())
    }
}
fn stored(host: &Host, id: &str) -> Result<Value> {
    Ok(host
        .database
        .record(LINKS, id)
        .map_err(|_| storage())?
        .ok_or_else(unknown)?)
}
async fn resolve(host: &Host, id: &str) -> Result<Remote> {
    ensure!(host.links_enabled(), disabled());
    let link = stored(host, id)?;
    ensure!(active(&link), expired());
    let client = client()?;
    let (descriptor, bases) = find(&client, &addresses(&link), Some(id)).await?;
    let token = host
        .database
        .read(|db| vault::get(host, db, &key(id)))
        .map_err(|_| storage())?
        .ok_or_else(expired)?;
    let remote = Remote {
        client,
        base: bases[0].clone(),
        link,
        descriptor,
        token,
    };
    remote.check(host)?;
    Ok(remote)
}
fn names(host: &Host) -> Result<Value> {
    let links = host
        .database
        .list(LINKS)?
        .into_iter()
        .filter(active)
        .map(|v| json!({"environmentId":v["environmentId"],"label":v["label"]}))
        .collect::<Vec<_>>();
    Ok(json!({"links":links}))
}
async fn list(host: &Host) -> Result<Value> {
    let enabled = host.links_enabled();
    let client = client()?;
    let links = stream::iter(host.database.list(LINKS)?)
        .map(|mut link| {
            let client = client.clone();
            async move {
                let status = if !active(&link) {
                    "expired"
                } else if enabled
                    && let Ok(Ok((found, _))) = tokio::time::timeout(
                        Duration::from_secs(3),
                        find(&client, &addresses(&link), link["environmentId"].as_str()),
                    )
                    .await
                {
                    link["label"] = found["label"].clone();
                    "reachable"
                } else {
                    "unreachable"
                };
                link["status"] = json!(status);
                link
            }
        })
        .buffered(6)
        .collect::<Vec<_>>()
        .await;
    Ok(json!({"links":links}))
}
pub(crate) async fn request(
    host: &Shared,
    method: &str,
    input: &Value,
    session: Option<&Session>,
    stream: Option<&crate::rpc::Stream>,
) -> Result<Value> {
    match method {
        m if m.starts_with("threadHandoff.") => handoff::request(host, method, input).await,
        "peerLinks.answerRequest" => cards::answer(host, input).await,
        "peerLinks.link" => oauth::link(host, input, false).await,
        "peerLinks.names" => names(host),
        "peerLinks.list" => list(host).await,
        "peerLinks.unlink" => oauth::unlink(host, required(input, "environmentId")?).await,
        "peerLinks.pairClient" | "peerLinks.pairLink" => {
            oauth::pair(host, method, input, session).await
        }
        "peerLinks.subscribeThread" | "peerLinks.threadHistoryPage" | "peerLinks.threadItem" => {
            relay::thread(host, method, input, stream).await
        }
        _ => bail!("Unknown peer operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_only_travel_to_trusted_origins() {
        for bad in [
            "http://100.64.0.1",
            "http://localhost.example",
            "http://ts.net",
            "file:///tmp",
            "https://name:pass@t3.example",
            "http://192.168.42.1",
            "http://node.ts.net.example",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
        for ok in [
            "http://127.0.0.1",
            "http://[::1]",
            "https://example.org",
            "http://node.ts.net",
            "http://[fd7a:115c:a1e0::12]",
        ] {
            assert_eq!(origin(ok).unwrap(), ok);
        }
        assert_eq!(
            origin("https://example.org/pair#token=secret").unwrap(),
            "https://example.org"
        );
    }
}
