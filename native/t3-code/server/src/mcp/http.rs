//! Single-turn, loopback MCP transport. A key authenticates one provider
//! process and cannot be reused in a later turn, even with a resumed model.
use super::*;
use crate::{auth, worker::Turn};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_util::sync::CancellationToken;

mod uploads;
pub(super) use uploads::NAMES as UPLOADS;
pub(crate) struct Listener {
    cancel: CancellationToken,
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
struct Context {
    turn: Turn,
    key: String,
    authority: String,
    cancel: CancellationToken,
    calls: Mutex<HashMap<String, CancellationToken>>,
    budget: Arc<Semaphore>,
    uploads: Mutex<HashMap<String, String>>,
    transfers: Arc<Semaphore>,
}
pub(crate) async fn attach(turn: &mut Turn) -> Result<Listener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let authority = listener.local_addr()?.to_string();
    let key = format!("Bearer {}", auth::secret());
    let cancel = turn.host.shutdown.child_token();
    let state = Arc::new(Context {
        turn: turn.clone(),
        key: key.clone(),
        authority: authority.clone(),
        cancel: cancel.clone(),
        uploads: Mutex::new(HashMap::new()),
        transfers: Arc::new(Semaphore::new(2)),
        calls: Mutex::new(HashMap::new()),
        budget: Arc::new(Semaphore::new(16)),
    });
    let gateway = gateway::relay::mount(turn, &authority, &cancel)?;
    let app = Router::new()
        .route("/mcp", post(request).delete(close))
        .route("/api/attachments/upload/{token}", post(uploads::upload))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .with_state(state)
        .merge(gateway);
    let stop = cancel.clone();
    tokio::spawn(async move {
        let server = axum::serve(listener, app);
        tokio::select! {biased;_=stop.cancelled()=>{},result=server=>if result.is_err(){eprintln!("T3 tool listener closed");}}
    });
    turn.tools.servers.insert(
        "t3-code".into(),
        json!({"type":"http","url":format!("http://{authority}/mcp"),
        "headers":[{"name":"Authorization","value":key}]}),
    );
    Ok(Listener { cancel })
}

fn same_host(state: &Context, headers: &HeaderMap) -> bool {
    !state.cancel.is_cancelled()
        && !headers.contains_key("origin")
        && headers
            .get("host")
            .is_some_and(|h| h.as_bytes() == state.authority.as_bytes())
}
fn valid(state: &Context, headers: &HeaderMap) -> bool {
    same_host(state, headers)
        && headers
            .get("authorization")
            .is_some_and(|h| bool::from(h.as_bytes().ct_eq(state.key.as_bytes())))
}
async fn close(State(state): State<Arc<Context>>, headers: HeaderMap) -> StatusCode {
    if valid(&state, &headers) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::UNAUTHORIZED
    }
}
pub(super) fn rpc_error(id: &Value, code: i64, message: &str) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})).into_response()
}
async fn request(
    State(state): State<Arc<Context>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !valid(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = &body["id"];
    let method = s(&body, "method");
    let params = &body["params"];
    if body["jsonrpc"] != "2.0" || method.is_empty() {
        return rpc_error(id, -32600, "Invalid JSON-RPC request");
    }
    if method == "notifications/cancelled"
        && let Ok(calls) = state.calls.lock()
        && let Some(stop) = calls.get(&params["requestId"].to_string())
    {
        stop.cancel();
    }
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    if !id.is_number() && !id.is_string() {
        return rpc_error(&Value::Null, -32600, "Invalid request id");
    }
    let result = match method {
        "initialize" => {
            let version = match s(params, "protocolVersion") {
                v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25") => v,
                _ => "2025-11-25",
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},
                "serverInfo":{"name":"t3-code","title":"T3 Code","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":catalog::tools(&state.turn)}),
        "resources/list" => json!({"resources":[]}),
        "resources/templates/list" => json!({"resourceTemplates":[]}),
        "prompts/list" => json!({"prompts":[]}),
        "tools/call" => {
            let Ok(_slot) = state.budget.clone().try_acquire_owned() else {
                return rpc_error(id, -32000, "Too many simultaneous calls");
            };
            let name = s(params, "name").to_owned();
            let Some(tool) = catalog::lookup(&state.turn, &name) else {
                return rpc_error(id, -32602, "Unknown tool");
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !catalog::valid(tool, &args) {
                return rpc_error(id, -32602, "Input does not match this tool's schema");
            }
            if UPLOADS.contains(&name.as_str()) {
                let holder = state.clone();
                let output =
                    tokio::task::spawn_blocking(move || uploads::invoke(&holder, &name, args))
                        .await
                        .unwrap_or_else(|_| Err(anyhow!("Upload service interrupted")));
                return Json(json!({"jsonrpc":"2.0","id":id,"result":response_body(output)}))
                    .into_response();
            }
            let cancel = state.cancel.child_token();
            let key = id.to_string();
            if let Ok(mut calls) = state.calls.lock() {
                if calls.contains_key(&key) {
                    return rpc_error(id, -32600, "Request already in progress");
                }
                calls.insert(key.clone(), cancel.clone());
            }
            let response = tokio::select! {
                biased;
                _=cancel.cancelled()=>Err(anyhow!("Tool call cancelled")),
                result=actions::invoke(&state.turn,&name,args)=>result,
            };
            if let Ok(mut calls) = state.calls.lock() {
                calls.remove(&key);
            }
            if cancel.is_cancelled() {
                return rpc_error(id, -32800, "Request cancelled");
            }
            tool_response(&name, response)
        }
        _ => return rpc_error(id, -32601, "Unsupported method"),
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}
fn tool_response(name: &str, mut response: Result<Value>) -> Value {
    if matches!(
        name,
        "preview_snapshot" | "html_preview" | "device_screenshot"
    ) && let Ok(value) = &mut response
        && let Some(screenshot) = value.get_mut("screenshot").and_then(Value::as_object_mut)
        && let Some(Value::String(data)) = screenshot.remove("data")
    {
        let mut body = response_body(response);
        if body["isError"] != true {
            body["content"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"image","data":data,"mimeType":"image/png"}));
        }
        return body;
    }
    response_body(response)
}
pub(super) fn response_body(response: Result<Value>) -> Value {
    match response {
        Ok(value) => {
            let printable = value.to_string();
            if printable.len() > 4 * 1024 * 1024 {
                return response_body(Err(anyhow!("Result too large. Narrow the request.")));
            }
            let mut body = json!({"content":[{"type":"text","text":printable}]});
            if value.is_object() {
                body["structuredContent"] = value;
            }
            body
        }
        Err(err) => {
            json!({"content":[{"type":"text","text":err.to_string().chars().take(4000).collect::<String>()}],"isError":true})
        }
    }
}
