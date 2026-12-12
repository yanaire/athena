//! A host can join an account only after an independent device approves
//! the signed request. Disk and local clients see a masked address only.
use super::*;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(super) const KEY: &str = "host-request";

fn code(id: &str, thumb: &str) -> String {
    let digest = Sha256::digest(format!("t3-host-request-code-v1:{id}:{thumb}"));
    let bits = digest[..5]
        .iter()
        .fold(0u64, |acc, &v| acc << 8 | u64::from(v));
    let mut output = String::new();
    for i in (0..8).rev() {
        if i == 3 {
            output.push('-');
        }
        output.push(b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"[((bits >> (i * 5)) & 31) as usize] as char);
    }
    output
}
fn relay_url(input: &Value) -> Result<String> {
    let text = input["relayUrl"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .or_else(|| std::env::var("T3CODE_RELAY_URL").ok())
        .context("Set a Connect relay URL")?;
    let url = crate::mcp::settings::address(&text)?;
    ensure!(
        url.query().is_none() && url.path() == "/" && text.len() <= 2048,
        "Use a Connect relay origin"
    );
    Ok(url.origin().ascii_serialization())
}
fn current(host: &Host) -> Result<Value> {
    Ok(host.database.record(STATE, KEY)?.unwrap_or_default())
}
fn active(request: &Value) -> bool {
    matches!(s(request, "status"), "pending" | "approved")
}
fn deadline(request: &Value) -> Result<OffsetDateTime> {
    Ok(OffsetDateTime::parse(
        required(request, "expiresAt")?,
        &Rfc3339,
    )?)
}
fn store(host: &Host, r: &Value) -> Result<Value> {
    host.database.put(STATE, KEY, r)?;
    Ok(r.clone())
}
fn check(view: &Value, expected: Option<&str>) -> Result<()> {
    let id = required(view, "requestId")?;
    ensure!(
        expected.is_none_or(|old| old == id)
            && id.len() <= 256
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
        "Unexpected Connect request ID"
    );
    ensure!(
        matches!(
            s(view, "status"),
            "pending" | "approved" | "rejected" | "expired" | "cancelled" | "linked"
        ),
        "Invalid Connect request status"
    );
    deadline(view)?;
    Ok(())
}
pub(super) fn overview(host: &Host) -> Result<Value> {
    let mut state = link_status(host, true)?;
    login::summary(host, &mut state)?;
    state["hostRequest"] = current(host)?;
    state["configuredUrl"] = json!(relay_url(&Value::Null).ok());
    state["runtime"] = host.connect.current();
    state["origin"] = json!(host.connection_origin());
    let options = host.database.record(STATE, OPTIONS)?.unwrap_or_default();
    state["liveActivitiesEnabled"] = json!(options["liveActivitiesEnabled"] == true);
    Ok(state)
}
async fn post(relay: &str, suffix: &str, proof: &str) -> Result<Value> {
    let endpoint = format!("{relay}/v1/host-requests{suffix}");
    let res = http_client(if suffix.ends_with("/link") { 120 } else { 12 })?
        .post(endpoint)
        .json(&json!({"proof":proof}))
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Connect server unreachable"))?;
    match res.status().as_u16() {
        404 | 410 => bail!("Connect request expired"),
        409 => bail!("Connect request superseded"),
        400 | 422 => bail!("Invalid Connect request"),
        _ => body(res).await,
    }
}
async fn action(host: &Host, request: &Value, op: &str) -> Result<Value> {
    let id = required(request, "requestId")?;
    let relay = relay_url(request)?;
    let (token, hash) = proof::enrollment(host, &relay, json!({"action":op,"requestId":id}))?;
    ensure!(
        hash == request["hostKeyThumbprint"],
        "Host identity changed"
    );
    let response = post(&relay, &format!("/{id}/{op}"), &token).await?;
    check(&response, Some(id))?;
    Ok(response)
}
pub(super) async fn clear(host: &Host) -> Result<()> {
    let record = current(host)?;
    host.database.delete(STATE, KEY)?;
    if active(&record) {
        let _ = action(host, &record, "cancel").await;
    }
    Ok(())
}
fn mask(address: &str) -> Result<String> {
    let invalid = "Enter a valid account email";
    let (user, domain) = address.split_once('@').context(invalid)?;
    ensure!(
        address.len() <= 320
            && address
                .chars()
                .all(|c| !c.is_whitespace() && !c.is_control())
            && !domain.contains('@')
            && domain.contains('.')
            && domain.split('.').all(|p| !p.is_empty()),
        invalid
    );
    Ok(format!(
        "{}***@{domain}",
        user.chars().next().context(invalid)?
    ))
}
async fn enroll(host: &Shared, input: &Value) -> Result<Value> {
    ensure!(config(host)?.is_null(), "Unlink the existing account first");
    let address = required(input, "address")?.trim();
    let masked = mask(address)?;
    let url = relay_url(input)?;
    let _ = proof::local_origin(host)?;
    ensure!(
        client::resolve(host, false).await?["status"] == "available",
        "Install a compatible relay client first"
    );
    let desc = host.environment();
    let name = sysinfo::System::host_name()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".into());
    let fields = json!({"action":"create","address":address,"managedTunnelsEnabled":true,
        "reported":{"hostName":name.chars().take(128).collect::<String>(),"version":desc["serverVersion"],
            "platform":desc["platform"]["os"],"arch":desc["platform"]["arch"]}});
    let (token, thumb) = proof::enrollment(host, &url, fields)?;
    let old = current(host)?;
    let response = post(&url, "", &token).await?;
    check(&response, None)?;
    let id = required(&response, "requestId")?;
    let record = store(
        host,
        &json!({"requestId":id,"hostKeyThumbprint":thumb,"code":code(id,&thumb),"for":masked,
        "status":response["status"],"relayUrl":url,"expiresAt":response["expiresAt"],"lastError":null}),
    )?;
    if active(&old) && (old["requestId"] != id || old["relayUrl"] != url) {
        let _ = action(host, &old, "cancel").await;
    }
    host.connect.wake.notify_one();
    Ok(record)
}
async fn link(host: &Shared, record: &Value, challenge: &str) -> Result<()> {
    let origin = host
        .connection_origin()
        .context("Start the local T3 server before linking")?;
    let relay = relay_url(record)?;
    let proof = proof::link(
        host,
        &json!({"relayIssuer":relay,"challenge":challenge,"endpoint":{"providerKind":"cloudflare_tunnel",
        "httpBaseUrl":origin,"wsBaseUrl":origin.replacen("http:","ws:",1)}}),
    )?;
    let id = required(record, "requestId")?;
    let mut result = post(
        &relay,
        &format!("/{id}/link"),
        proof.as_str().context("Invalid proof")?,
    )
    .await?;
    ensure!(
        result["ok"] == true
            && result["environmentId"] == host.database.environment
            && result["endpointRuntime"]["providerKind"] == "cloudflare_tunnel"
            && s(&result, "relayIssuer").trim_end_matches('/') == relay,
        "Relay linked a different environment"
    );
    ensure!(
        host.connection_origin().as_deref() == Some(&origin),
        "Host origin changed"
    );
    result["relayUrl"] = json!(relay);
    apply(host, &result).await?;
    Ok(())
}
async fn step(host: &Shared, r: &mut Value) -> Result<()> {
    if config(host)?.is_object() {
        r["status"] = json!("cancelled");
        let _ = action(host, r, "cancel").await;
        return Ok(());
    }
    if deadline(r)? <= OffsetDateTime::now_utc() {
        r["status"] = json!("expired");
        return Ok(());
    }
    if host.connection_origin().is_none() {
        return Ok(());
    }
    let reply = action(host, r, "poll").await?;
    r["expiresAt"] = reply["expiresAt"].clone();
    r["lastError"] = Value::Null;
    r["status"] = reply["status"].clone();
    if r["status"] == "approved" {
        ensure!(
            deadline(r)? > OffsetDateTime::now_utc(),
            "Connect request expired"
        );
        if let Some(challenge) = reply["challenge"].as_str() {
            link(host, r, challenge).await?;
            r["status"] = json!("linked");
        }
    } else if r["status"] == "linked" {
        r["status"] = json!("failed");
        r["lastError"] = json!("The relay did not return host credentials. Request a new link.");
    }
    Ok(())
}
pub(super) async fn request(host: &Shared, op: &str, input: &Value) -> Result<Value> {
    if op == "enroll" {
        return enroll(host, input).await;
    }
    let mut record = current(host)?;
    ensure!(active(&record), "No active Connect request");
    if let Some(id) = input["requestId"].as_str() {
        ensure!(record["requestId"] == id, "Connect request changed");
    }
    if op == "cancel" {
        record["status"] = json!("cancelled");
        record["lastError"] = Value::Null;
        store(host, &record)?;
        if action(host, &record, "cancel").await.is_err() {
            record["lastError"] = json!("Cancelled locally. Relay did not confirm.");
        }
    } else if let Err(error) = step(host, &mut record).await {
        let msg = error.to_string();
        match msg.as_str() {
            "Connect request expired" => record["status"] = json!("expired"),
            "Connect request superseded"
            | "Host identity changed"
            | "Relay authorization rejected"
            | "Invalid Connect request" => record["status"] = json!("failed"),
            _ => {}
        }
        record["lastError"] = json!(if active(&record) {
            "Unable to link yet. The host will retry."
        } else {
            "Request no longer valid."
        });
    }
    store(host, &record)
}
pub(super) async fn service(host: Shared) {
    let mut fast = tokio::time::Instant::now();
    loop {
        let pending = current(&host).is_ok_and(|r| active(&r));
        let delay = if pending && fast.elapsed() < Duration::from_secs(1800) {
            10
        } else {
            60
        };
        tokio::select! {
            _=host.shutdown.cancelled()=>return,
            _=host.connect.wake.notified()=>{fast=tokio::time::Instant::now();continue;},
            _=tokio::time::sleep(Duration::from_secs(delay))=>{}
        }
        if pending {
            tokio::select! {
                _=host.shutdown.cancelled()=>return,
                _=async{
                    let _guard=host.connect.guard.lock().await;
                    let _=request(&host,"poll",&Value::Null).await;
                }=>{}
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_full_address_in_summary() {
        assert_eq!(mask("test@example.org").unwrap(), "t***@example.org");
        for s in ["@a.co", "a@@a.co", "a@b.", "a@b", "bob smith@ab.cd"] {
            assert!(mask(s).is_err());
        }
        assert!(relay_url(&json!({"relayUrl":"http://example.org"})).is_err());
    }
}
