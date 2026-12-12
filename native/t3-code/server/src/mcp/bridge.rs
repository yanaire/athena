//! Translate line-delimited ACP child-process MCP into requests to a
//! turn-local listener. Only the listener has the upstream credentials.
use super::*;
use reqwest::{Client, header::HeaderValue, redirect::Policy};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Mutex,
    task::JoinSet,
};

const LIMIT: usize = 4 * 1024 * 1024;
pub const ACTION: &str = "_mcp-bridge";
use crate::setup::chatgpt::broker;
pub fn selected() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == ACTION || s == broker::ACTION)
}

pub(super) fn spec(name: &str, t: &Value) -> Option<Value> {
    let url = t["url"].as_str()?;
    let auth = rows(t, "headers")
        .iter()
        .find(|v| s(v, "name").eq_ignore_ascii_case("authorization"))?["value"]
        .as_str()?;
    if !valid(url, auth) {
        return None;
    }
    let program = std::env::current_exe().ok()?;
    Some(json!({"name":name,"command":program,"args":[ACTION],"env":[
        {"name":"T3CODE_BRIDGE_URL","value":url},{"name":"T3CODE_BRIDGE_KEY","value":auth}]}))
}

fn valid(url: &str, auth: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "http"
            && u.host_str() == Some("127.0.0.1")
            && u.port().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && (u.path() == "/mcp" || u.path().starts_with("/mcp/up/"))
    }) && auth.starts_with("Bearer ")
        && auth.len() > 20
}
struct Relay {
    client: Client,
    endpoint: String,
    key: HeaderValue,
    session: Mutex<Option<HeaderValue>>,
}
impl Relay {
    async fn request(&self, body: &Value) -> Result<Option<Value>> {
        let mut req = self
            .client
            .post(&self.endpoint)
            .header("Authorization", self.key.clone())
            .header("MCP-Protocol-Version", "2025-11-25")
            .header("Accept", "application/json, text/event-stream")
            .json(body);
        if let Some(v) = self.session.lock().await.clone() {
            req = req.header("Mcp-Session-Id", v);
        }
        let res = req.send().await?;
        ensure!(res.status().is_success(), "Tool listener unavailable");
        if body["method"] == "initialize" {
            *self.session.lock().await = res.headers().get("mcp-session-id").cloned();
        }
        if body["id"].is_null() {
            return Ok(None);
        }
        let value = crate::events::rpc(res, &body["id"], LIMIT * 3).await?;
        Ok(Some(value))
    }
}
async fn emit(output: &Mutex<tokio::io::Stdout>, value: Value) -> Result<()> {
    let mut buf = serde_json::to_vec(&value)?;
    buf.push(b'\n');
    let mut out = output.lock().await;
    out.write_all(&buf).await?;
    out.flush().await?;
    Ok(())
}

pub async fn run() -> Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == broker::ACTION)
    {
        return broker::helper().await;
    }
    let endpoint = std::env::var("T3CODE_BRIDGE_URL")?;
    let key = std::env::var("T3CODE_BRIDGE_KEY")?;
    ensure!(
        valid(&endpoint, &key),
        "Expected a turn-local tool listener"
    );
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .build()?;
    let relay = Arc::new(Relay {
        client,
        endpoint,
        key: HeaderValue::from_str(&key)?,
        session: Mutex::new(None),
    });
    let output = Arc::new(Mutex::new(tokio::io::stdout()));
    let mut input = BufReader::new(tokio::io::stdin());
    let mut calls = JoinSet::new();
    loop {
        while let Some(job) = calls.try_join_next() {
            job??;
        }
        let mut bytes = Vec::new();
        if (&mut input)
            .take((LIMIT + 1) as u64)
            .read_until(b'\n', &mut bytes)
            .await?
            == 0
        {
            break;
        }
        ensure!(bytes.len() <= LIMIT, "Line too long");
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(frame) = serde_json::from_slice::<Value>(&bytes) else {
            emit(
                &output,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}}),
            )
            .await?;
            continue;
        };
        if calls.len() >= 32 {
            if !frame["id"].is_null() {
                emit(&output,json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32000,"message":"Too many active requests"}})).await?;
            }
            continue;
        }
        let r = relay.clone();
        let write = output.clone();
        let init = matches!(
            s(&frame, "method"),
            "initialize" | "notifications/initialized"
        );
        let call = async move {
            match r.request(&frame).await{
                Ok(Some(v))=>emit(&write,v).await,
                Err(_) if !frame["id"].is_null()=>emit(&write,json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32000,"message":"Tool listener unavailable"}})).await,
                _=>Ok(())
            }
        };
        if init {
            call.await?;
        } else {
            calls.spawn(call);
        }
    }
    while let Some(job) = calls.join_next().await {
        job??;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_loopback() {
        let key = "Bearer an-opaque-temporary-capability";
        assert!(valid("http://127.0.0.1:31482/mcp", key));
        for s in [
            "http://127.0.0.1:3/other",
            "https://example.org:381/mcp",
            "http://localhost:1/mcp",
            "http://other@127.0.0.1:92/mcp",
        ] {
            assert!(!valid(s, key));
        }
    }
}
