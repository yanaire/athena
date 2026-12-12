//! One authenticated MCP session per forwarded call. Never retry a write
//! after dispatch: a disconnected peer might already have committed it.
use super::*;
use reqwest::{RequestBuilder, header::HeaderMap};
const PROTOCOL: &str = "2025-06-18";

fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

struct Close(Option<RequestBuilder>);
impl Drop for Close {
    fn drop(&mut self) {
        if let Some(request) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                let _ = request.send().await;
            });
        }
    }
}

fn validate(reply: &reqwest::Response) -> Result<()> {
    match reply.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => bail!(rejected()),
        v if v.is_success() => Ok(()),
        _ => bail!(unreachable()),
    }
}
fn unknown_result() -> Problem {
    problem(
        "unreachable",
        "Lost the reply from the linked environment. Check there before repeating a send or launch.",
    )
}

pub(crate) async fn invoke(
    host: &Host,
    id: &str,
    name: &str,
    args: Value,
    runtime: &str,
    interaction: &str,
    sender: Option<&Value>,
) -> Result<Value> {
    let runtime = managed::ceiling(runtime);
    managed::check_call(host, id, name, &args, runtime, interaction).await?;
    send(host, id, name, args, runtime, interaction, sender).await
}

pub(super) async fn send(
    host: &Host,
    id: &str,
    name: &str,
    mut args: Value,
    runtime: &str,
    interaction: &str,
    sender: Option<&Value>,
) -> Result<Value> {
    ensure!(
        rows(&args, "attachments").is_empty()
            && rows(&args, "threads")
                .iter()
                .all(|row| rows(row, "attachments").is_empty()),
        "Uploaded attachments belong to the source environment."
    );
    ensure!(
        id != host.database.environment,
        "Cannot forward to the same environment"
    );
    if let Some(fields) = args.as_object_mut() {
        fields.remove("environmentId");
    }
    let peer = resolve(host, id).await?;
    let url = format!("{}/mcp", peer.base);
    let mut headers = HeaderMap::new();
    headers.insert("accept", "application/json, text/event-stream".parse()?);
    headers.insert("t3-mode-limit", format!("{runtime}/{interaction}").parse()?);
    headers.insert(
        "t3-link-label",
        encode(&format!("T3 Code · {}", s(&host.environment(), "label"))).parse()?,
    );
    if let Some(sender) = sender {
        let title = s(sender, "title").chars().take(200).collect::<String>();
        headers.insert(
            "t3-sender-thread",
            format!(
                "{}/{}/{}",
                encode(&host.database.environment),
                encode(required(sender, "id")?),
                encode(&title)
            )
            .parse()?,
        );
        if let Some(key) = args["clientRequestId"].as_str() {
            args["clientRequestId"] = json!(format!(
                "fwd:{}",
                crate::digest(json!([sender["id"], key]).to_string())
            ));
        }
    }
    let post = |headers: &HeaderMap, body: Value| {
        peer.client
            .post(&url)
            .bearer_auth(&peer.token)
            .headers(headers.clone())
            .json(&body)
    };
    let init = post(
        &headers,
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":PROTOCOL,
        "capabilities":{},"clientInfo":{"name":"t3-code","version":env!("CARGO_PKG_VERSION")}}}),
    )
    .timeout(TIMEOUT)
    .send()
    .await
    .map_err(|_| unreachable())?;
    validate(&init)?;
    let transport = init
        .headers()
        .get("mcp-session-id")
        .cloned()
        .ok_or_else(incompatible)?;
    headers.insert("mcp-session-id", transport);
    headers.insert("mcp-protocol-version", PROTOCOL.parse()?);
    let _close = Close(Some(
        peer.client
            .delete(&url)
            .bearer_auth(&peer.token)
            .headers(headers.clone())
            .timeout(TIMEOUT),
    ));
    peer.record(host, init.headers())?;
    ensure!(
        events::rpc(init, &json!(0), 256 * 1024)
            .await
            .map_err(|_| incompatible())?["result"]
            .is_object(),
        incompatible()
    );
    let ready = post(
        &headers,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .timeout(TIMEOUT)
    .send()
    .await
    .map_err(|_| unreachable())?;
    validate(&ready)?;
    peer.check(host)?;
    let request = post(
        &headers,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let call = async {
        let reply = request
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|_| unknown_result())?;
        match reply.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => bail!(rejected()),
            StatusCode::OK => {}
            _ => bail!(unknown_result()),
        }
        let body = events::rpc(reply, &json!(1), MAX_RESPONSE)
            .await
            .map_err(|_| unknown_result())?;
        if body["error"].is_object() {
            bail!(
                "Linked environment rejected {name}: {}",
                s(&body["error"], "message")
                    .chars()
                    .take(1000)
                    .collect::<String>()
            );
        }
        let value = &body["result"];
        if flag(value, "isError") {
            let detail = rows(value, "content")
                .first()
                .map(|item| s(item, "text"))
                .unwrap_or("Tool failed");
            bail!(
                "Linked environment: {}",
                detail.chars().take(2000).collect::<String>()
            );
        }
        if let Some(content) = value.get("structuredContent") {
            return Ok(content.clone());
        }
        let text = rows(value, "content")
            .first()
            .map(|v| s(v, "text"))
            .ok_or_else(incompatible)?;
        serde_json::from_str(text).map_err(|_| incompatible().into())
    };
    let mut changes = host.database.record_changes.subscribe();
    tokio::pin!(call);
    loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>bail!("Server stopped"),
            change=changes.changed()=>{change?;peer.check(host)?;}
            outcome=&mut call=>return outcome,
        }
    }
}

pub(crate) async fn overview(host: &Host) -> Result<Value> {
    ensure!(host.links_enabled(), disabled());
    let data = list(host).await?;
    let entries=rows(&data,"links").iter().map(|link|json!({"environmentId":link["environmentId"],"label":link["label"],
        "status":link["status"],"access":link["access"],"expiresAt":link["expiresAt"],"lastError":link["lastError"]})).collect::<Vec<_>>();
    Ok(
        json!({"environmentId":host.database.environment,"links":entries,"notListed":"Ask the user to link another environment with t3_environment_link."}),
    )
}

pub(crate) async fn desktop(host: &Host, method: &str, input: &Value) -> Result<Value> {
    let id = required(input, "environmentId")?;
    let (tool, args) = match method {
        "desktop.peer.threads" => (
            "t3_thread_list",
            json!({"allProjects":true,"limit":100,"cursor":input["cursor"].as_u64().unwrap_or(0)}),
        ),
        "desktop.peer.projects" => ("t3_project_list", json!({"limit":100})),
        "desktop.peer.launch" => (
            "t3_thread_launch",
            json!({"projectId":required(input,"projectId")?,"title":required(input,"title")?,
            "message":required(input,"message")?,"clientRequestId":required(input,"clientRequestId")?,"runtimeMode":"approval-required"}),
        ),
        "desktop.peer.send" => (
            "t3_thread_send",
            json!({"threadId":required(input,"threadId")?,"message":required(input,"message")?,
            "clientRequestId":required(input,"clientRequestId")?}),
        ),
        "desktop.peer.stop" => (
            "t3_thread_interrupt",
            json!({"threadId":required(input,"threadId")?,"stop":true,"clientRequestId":crate::id()}),
        ),
        _ => bail!("Unknown desktop link operation"),
    };
    invoke(host, id, tool, args, "full-access", "default", None).await
}
