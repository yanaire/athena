//! OAuth MCP clients never get an RPC session. The transport identifier is
//! bound to the issuing grant on every request, including cancellation.
use super::*;
use crate::{Shared, auth::Session, server::Origin, worker::Turn};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct Connections {
    transports: Mutex<HashMap<String, Transport>>,
}
struct Transport {
    session: String,
    touched: Instant,
    cancel: CancellationToken,
    pending: Arc<Mutex<HashMap<String, CancellationToken>>>,
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/mcp", post(message).delete(close))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
}

fn unauthenticated(base: &str) -> Response {
    let mut response = StatusCode::UNAUTHORIZED.into_response();
    let challenge =
        format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\"");
    if let Ok(h) = HeaderValue::from_str(&challenge) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, h);
    }
    response
}

fn header<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers.get(key)?.to_str().ok()
}
fn add_headers(mut response: Response, transport: &str, session: &Session) -> Response {
    if let Ok(value) = HeaderValue::from_str(transport) {
        response.headers_mut().insert("mcp-session-id", value);
    }
    if session.peer()
        && let Ok(value) = HeaderValue::from_str(&crate::timestamp(session.expires))
    {
        response.headers_mut().insert("t3-link-expires-at", value);
    }
    response
}

async fn close(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = host.auth.mcp(&host, &headers) else {
        return unauthenticated(&base);
    };
    let Some(key) = header(&headers, "mcp-session-id") else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Ok(mut transports) = host.remote.transports.lock()
        && transports
            .get(key)
            .is_some_and(|item| item.session == session.id)
    {
        transports.remove(key);
        return StatusCode::NO_CONTENT.into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

fn modes(access: &str, header: Option<&str>) -> Option<(&'static str, &'static str)> {
    let all = [
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access",
    ];
    let mut ceiling = if access == "read-only" {
        0
    } else {
        all.iter().position(|&m| m == access)?
    };
    let mut interaction = "default";
    if let Some(limit) = header {
        let (runtime, view) = limit.split_once('/')?;
        ceiling = ceiling.min(all.iter().position(|&m| m == runtime)?);
        if view == "plan" {
            interaction = "plan";
        } else if view != "default" {
            return None;
        }
    }
    // A previously issued high-access link is still bounded by the current
    // machine policy. Preserve the narrower of link, caller and admin.
    let mode = all[..=ceiling]
        .iter()
        .rev()
        .find(|mode| crate::policy::mode_allowed(mode))?;
    Some((*mode, interaction))
}

fn caller(host: Shared, session: &Session, headers: &HeaderMap) -> Result<Turn> {
    let (mode, interaction) =
        modes(session.level(), header(headers, "t3-mode-limit")).context("Invalid mode limit")?;
    let settings = host.database.settings()?;
    let mut selection = settings["defaultModelSelection"].clone();
    if !selection["instanceId"].is_string() {
        selection = crate::config::selection();
    }
    let provider = required(&selection, "instanceId")?.to_owned();
    let driver =
        crate::config::providers::driver(&settings, &provider).unwrap_or_else(|_| provider.clone());
    let mut intent = json!({});
    if session.peer() {
        if let Some(raw) = header(headers, "t3-link-label").filter(|v| v.len() <= 1024) {
            intent["linkLabel"] = json!(
                url::form_urlencoded::parse(format!("x={}", raw.replace('+', "%2B")).as_bytes())
                    .next()
                    .map(|(_, label)| label
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(100)
                        .collect::<String>())
            );
        }
        if let Some(raw) = header(headers, "t3-sender-thread")
            .filter(|v| v.len() <= 4096 && v.split('/').count() == 3)
        {
            let parts = raw
                .split('/')
                .map(|s| {
                    url::form_urlencoded::parse(format!("x={s}").as_bytes())
                        .next()
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>();
            intent["sender"] =
                json!({"environmentId":parts[0],"threadId":parts[1],"title":parts[2]});
        }
    }
    Ok(Turn {
        external: Some(session.clone()),
        cwd: host.roots.project.clone(),
        host,
        thread: String::new(),
        run: String::new(),
        model: s(&selection, "model").into(),
        provider,
        driver,
        profile: Value::Null,
        tools: Default::default(),
        mode: mode.into(),
        interaction: interaction.into(),
        selection,
        message: Value::Null,
        session: None,
        intent,
    })
}

async fn message(
    State(host): State<Shared>,
    Extension(Origin(base)): Extension<Origin>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let Some(session) = host.auth.mcp(&host, &headers) else {
        return unauthenticated(&base);
    };
    if session.peer() && !host.links_enabled() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let method = s(&body, "method");
    let id = &body["id"];
    let params = &body["params"];
    if body["jsonrpc"] != "2.0"
        || method.is_empty()
        || !(id.is_number() || id.is_string() || id.is_null())
    {
        return http::rpc_error(&Value::Null, -32600, "Malformed request");
    }
    let Ok(turn) = caller(host.clone(), &session, &headers) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let key = if method == "initialize" {
        let mut transports = match host.remote.transports.lock() {
            Ok(v) => v,
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
        transports.retain(|_, t| {
            !t.cancel.is_cancelled() && t.touched.elapsed() < Duration::from_secs(3600)
        });
        if transports.len() >= 1024
            || transports
                .values()
                .filter(|t| t.session == session.id)
                .count()
                >= 32
        {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        let key = crate::id();
        transports.insert(
            key.clone(),
            Transport {
                session: session.id.clone(),
                touched: Instant::now(),
                cancel: session.revoked.child_token(),
                pending: Default::default(),
            },
        );
        key
    } else if let Some(id) = header(&headers, "mcp-session-id") {
        id.into()
    } else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (cancel, pending) = {
        let mut transports = match host.remote.transports.lock() {
            Ok(v) => v,
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
        let Some(transport) = transports.get_mut(&key).filter(|t| {
            t.session == session.id
                && !t.cancel.is_cancelled()
                && t.touched.elapsed() < Duration::from_secs(3600)
        }) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        transport.touched = Instant::now();
        (transport.cancel.clone(), transport.pending.clone())
    };
    if method == "notifications/cancelled"
        && let Ok(pending) = pending.lock()
        && let Some(call) = pending.get(&params["requestId"].to_string())
    {
        call.cancel();
    }
    if id.is_null() {
        return add_headers(StatusCode::ACCEPTED.into_response(), &key, &session);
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
        "tools/list" => json!({"tools":catalog::tools(&turn)}),
        "resources/list" => json!({"resources":[]}),
        "resources/templates/list" => json!({"resourceTemplates":[]}),
        "prompts/list" => json!({"prompts":[]}),
        "tools/call" => {
            let name = s(params, "name");
            let Some(tool) = catalog::lookup(&turn, name) else {
                return http::rpc_error(id, -32602, "Unavailable tool");
            };
            let input = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !catalog::valid(tool, &input) {
                return http::rpc_error(id, -32602, "Invalid input");
            }
            let cancel = cancel.child_token();
            let call = id.to_string();
            {
                let mut calls = pending.lock().unwrap();
                if calls.len() >= 16 || calls.contains_key(&call) {
                    return http::rpc_error(
                        id,
                        -32000,
                        "Too many concurrent calls or duplicate request",
                    );
                }
                calls.insert(call.clone(), cancel.clone());
            }
            let _cleanup = DropCall(pending, call);
            let outcome = tokio::select! {
                biased;
                _=host.shutdown.cancelled()=>return StatusCode::SERVICE_UNAVAILABLE.into_response(),
                _=cancel.cancelled()=>return http::rpc_error(id,-32800,"Request cancelled"),
                result=actions::invoke(&turn,name,input)=>result,
            };
            http::response_body(outcome)
        }
        _ => return http::rpc_error(id, -32601, "Unsupported method"),
    };
    add_headers(
        Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response(),
        &key,
        &session,
    )
}

struct DropCall(Arc<Mutex<HashMap<String, CancellationToken>>>, String);
impl Drop for DropCall {
    fn drop(&mut self) {
        if let Ok(mut calls) = self.0.lock() {
            calls.remove(&self.1);
        }
    }
}

impl Host {
    pub(crate) fn links_enabled(&self) -> bool {
        self.database
            .settings()
            .is_ok_and(|s| s["linkedEnvironmentsEnabled"] == true)
    }
}

pub(crate) fn fenced(thread: &Value) -> bool {
    let origin = &thread["linkOrigin"];
    origin.is_object() && origin["access"] != "full-access" && origin["adopted"] != true
}

pub(super) fn available(session: &Session, turn: &Turn, name: &str) -> bool {
    if !session.permits("orchestration:read") {
        return false;
    }
    if matches!(
        name,
        "t3_thread_read"
            | "t3_thread_list"
            | "t3_thread_search"
            | "t3_thread_wait"
            | "t3_project_list"
            | "t3_project_read"
            | "t3_environment_read"
            | "orchestrator_capabilities"
            | "list_scheduled_tasks"
            | "t3_mcp_servers_read"
            | "t3_theme_read"
            | "list_issues"
            | "read_issue"
            | "list_thread_issues"
            | "pull_request_list"
            | "pull_request_read"
            | "list_thread_pull_requests"
            | "read_pull_request_guide"
            | "ci_logs"
            | "tool_search"
    ) {
        return true;
    }
    if session.level() == "read-only" || !session.permits("orchestration:operate") {
        return false;
    }
    if name == "t3_thread_import" {
        return session.peer();
    }
    if matches!(
        name,
        "t3_thread_launch"
            | "create_threads"
            | "t3_attachment_prepare_upload"
            | "t3_attachment_discard"
            | "t3_thread_send_attachments"
    ) {
        return true;
    }
    if turn.interaction == "plan" {
        return false;
    }
    if matches!(
        name,
        "t3_thread_organize"
            | "t3_thread_send"
            | "t3_thread_interrupt"
            | "t3_thread_update"
            | "t3_thread_transfer"
            | "t3_pending_request"
            | "t3_queue"
            | "t3_thread_configure"
            | "link_pull_request"
            | "link_pull_requests"
            | "unlink_pull_request"
            | "unlink_pull_requests"
            | "link_issue"
            | "unlink_issue"
    ) {
        return true;
    }
    turn.mode == "full-access"
        && matches!(
            name,
            "t3_project_create"
                | "t3_project_update"
                | "t3_project_delete"
                | "t3_project_clone"
                | "t3_environment_preferences_update"
                | "t3_mcp_server_update"
                | "t3_theme_set"
                | "schedule_task"
                | "delete_scheduled_task"
                | "run_scheduled_task_now"
                | "t3_workflow"
                | "create_issue"
                | "comment_on_issue"
                | "set_issue_state"
                | "watch_pull_request"
                | "unwatch_pull_request"
                | "write_pull_request_guides"
                | "pull_request_update"
                | "pull_request_respond"
                | "pull_request_review"
                | "pull_request_merge"
                | "ci_rerun"
        )
}

#[cfg(test)]
mod tests {
    #[test]
    fn mode_header_only_narrows() {
        assert_eq!(
            super::modes("auto", Some("full-access/plan")),
            Some(("auto", "plan"))
        );
        assert_eq!(
            super::modes("full-access", Some("auto-accept-edits/default")),
            Some(("auto-accept-edits", "default"))
        );
        assert_eq!(super::modes("full-access", Some("inherit/default")), None);
        assert_eq!(super::modes("full-access", Some("auto/default/plan")), None);
    }
}
