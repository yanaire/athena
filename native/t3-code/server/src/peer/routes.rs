use super::*;
use axum::{
    Extension, Json, Router,
    extract::{OriginalUri, Query, State},
    http::{HeaderMap, HeaderValue, header},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use std::convert::Infallible;
use tokio_util::sync::CancellationToken;

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/peer-link/client-pairing", post(pair))
        .route("/api/links/thread/stream", get(thread))
        .route("/api/links/thread/history", get(thread))
        .route("/api/links/thread/item", get(thread))
}

fn authorize(host: &Host, headers: &HeaderMap) -> Result<Session, StatusCode> {
    if headers.contains_key(header::ORIGIN) {
        return Err(StatusCode::FORBIDDEN);
    }
    let session = host
        .auth
        .mcp(host, headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !session.peer() || !session.permits("orchestration:read") || !host.links_enabled() {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(session)
}
fn expiry(mut response: Response, session: &Session) -> Response {
    if let Ok(value) = HeaderValue::from_str(&timestamp(session.expires)) {
        response.headers_mut().insert("t3-link-expires-at", value);
    }
    response
}

async fn pair(
    State(host): State<Shared>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Result<Response, StatusCode> {
    let session = authorize(&host, &headers)?;
    if session.level() != "full-access" || !crate::policy::mode_allowed("full-access") {
        return Err(StatusCode::FORBIDDEN);
    }
    let label = input["clientLabel"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 192 && !s.contains(char::is_control))
        .ok_or(StatusCode::BAD_REQUEST)?;
    let payload = if let Some(link) = input.get("link") {
        if auth::access::access_levels(s(link, "access")).is_err() {
            return Err(StatusCode::BAD_REQUEST);
        }
        json!({"purpose":"peer-link","access":link["access"],"label":label})
    } else {
        let scopes = auth::STANDARD
            .iter()
            .copied()
            .filter(|scope| rows(&input, "scopes").iter().any(|s| s == *scope))
            .collect::<Vec<_>>();
        if scopes.is_empty() {
            return Err(StatusCode::FORBIDDEN);
        }
        json!({"scopes":scopes,"label":label})
    };
    let grant = host
        .auth
        .action(&host, None, "pairing-token", &payload)
        .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(expiry(
        Json(json!({"credential":grant["credential"],"expiresAt":grant["expiresAt"]}))
            .into_response(),
        &session,
    ))
}

#[derive(serde::Deserialize)]
struct Params {
    thread: String,
    cursor: Option<String>,
    item: Option<String>,
}

async fn thread(
    State(host): State<Shared>,
    headers: HeaderMap,
    lifetime: Option<Extension<CancellationToken>>,
    OriginalUri(uri): OriginalUri,
    Query(p): Query<Params>,
) -> Result<Response, StatusCode> {
    let session = authorize(&host, &headers)?;
    if p.thread.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let changes = host.database.changes.subscribe();
    let settings = host.database.config_changes.subscribe();
    let snapshot = match uri.path().rsplit('/').next() {
        Some("history") => host.database.history_page(
            &p.thread,
            p.cursor.as_deref().ok_or(StatusCode::BAD_REQUEST)?,
        ),
        Some("item") => host.database.query_thread(
            "orchestration.getTurnItem",
            &json!({"threadId":p.thread,"itemId":p.item.ok_or(StatusCode::BAD_REQUEST)?}),
        ),
        _ => host.database.bounded(&p.thread),
    }
    .map_err(|_| StatusCode::NOT_FOUND)?;
    if !uri.path().ends_with("/stream") {
        return Ok(expiry(Json(snapshot).into_response(), &session));
    }
    let stop = lifetime
        .map(|s| s.0)
        .unwrap_or_else(|| host.shutdown.clone());
    let caller = session.clone();
    let data = stream::unfold(
        (Some(snapshot), changes, settings),
        move |(mut initial, mut watch, mut config)| {
            let (host, stop, caller, thread) =
                (host.clone(), stop.clone(), caller.clone(), p.thread.clone());
            async move {
                loop {
                    if !caller.permits("orchestration:read")
                        || !host.links_enabled()
                        || stop.is_cancelled()
                    {
                        return None;
                    }
                    if let Some(v) = initial.take() {
                        let event = Event::default().json_data(&v).ok()?;
                        return Some((Ok::<Event, Infallible>(event), (None, watch, config)));
                    }
                    tokio::select! {
                        _=stop.cancelled()=>return None,
                        _=caller.revoked.cancelled()=>return None,
                        _=tokio::time::sleep(Duration::from_secs(20))=>{},
                        value=config.changed()=>if value.is_err(){return None;},
                        value=watch.changed()=>{
                            value.ok()?;
                            initial=Some(host.database.bounded(&thread).ok()?);
                        }
                    }
                }
            }
        },
    );
    Ok(expiry(
        Sse::new(data)
            .keep_alive(
                KeepAlive::new()
                    .interval(Duration::from_secs(20))
                    .text("ping"),
            )
            .into_response(),
        &session,
    ))
}
