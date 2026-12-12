use super::*;
use crate::{Shared, auth, worker::Turn};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path as Parameter, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
};
use std::collections::HashSet;
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

struct Scope {
    turn: Turn,
    authority: String,
    client: reqwest::Client,
    cancel: CancellationToken,
    routes: HashMap<String, Route>,
}
struct Route {
    auth: String,
    grant: String,
    key: String,
    sessions: Mutex<HashSet<String>>,
}
pub(in crate::mcp) fn mount(
    turn: &mut Turn,
    authority: &str,
    cancel: &CancellationToken,
) -> Result<Router> {
    if !enabled(&turn.host)? {
        return Ok(Router::new());
    }
    let mut state = Scope {
        turn: turn.clone(),
        authority: authority.to_owned(),
        cancel: cancel.clone(),
        routes: HashMap::new(),
        client: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    };
    for (name, t) in &mut turn.tools.servers {
        if t["type"] != "http" {
            continue;
        }
        let key = key(name, t);
        let Some(grant) = oauth::load(&turn.host, &key)? else {
            if let Some(oauth) = t.get_mut("oauth").and_then(Value::as_object_mut) {
                oauth.remove("clientSecret");
            }
            continue;
        };
        let auth = format!("Bearer {}", auth::secret());
        *t = json!({"type":"http","url":format!("http://{authority}/mcp/up/{name}"),"headers":[{"name":"Authorization","value":auth}]});
        state.routes.insert(
            name.clone(),
            Route {
                auth,
                key,
                grant: required(&grant, "id")?.to_owned(),
                sessions: Mutex::new(HashSet::new()),
            },
        );
    }
    if state.routes.is_empty() {
        return Ok(Router::new());
    }
    Ok(Router::new()
        .route("/mcp/up/{name}", any(request))
        .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
        .with_state(Arc::new(state)))
}
impl Scope {
    fn allowed(&self, name: &str) -> bool {
        if self.cancel.is_cancelled() {
            return false;
        }
        let Some(route) = self.routes.get(name) else {
            return false;
        };
        let host = &self.turn.host;
        if !enabled(host).unwrap_or(false)
            || (!host.apps.accepts(&self.turn)
                && crate::mcp::actions::check_caller(&self.turn).is_err())
        {
            return false;
        }
        host.session_tools(&self.turn.thread)
            .is_ok_and(|tools| tools.servers.get(name) == self.turn.tools.servers.get(name))
            && oauth::load(host, &route.key)
                .ok()
                .flatten()
                .is_some_and(|v| v["id"] == route.grant)
    }
}
async fn access(host: Shared, r: &Route, t: &Value, force: Option<String>) -> Result<String> {
    let (key, grant, t) = (r.key.clone(), r.grant.clone(), t.clone());
    tokio::task::spawn_blocking(move || oauth::token(&host, &key, &t, &grant, force.as_deref()))
        .await?
}
async fn request(
    State(scope): State<Arc<Scope>>,
    Parameter(name): Parameter<String>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(route) = scope.routes.get(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !matches!(method, Method::GET | Method::POST | Method::DELETE) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if headers.contains_key("origin")
        || headers
            .get("host")
            .is_none_or(|v| v != scope.authority.as_str())
        || headers
            .get("authorization")
            .is_none_or(|v| !bool::from(v.as_bytes().ct_eq(route.auth.as_bytes())))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    if let Some(id) = &session
        && !route.sessions.lock().unwrap().contains(id)
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if headers.contains_key("mcp-session-id") && session.is_none() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let db = &scope.turn.host.database;
    let mut conf = db.config_changes.subscribe();
    let mut changes = db.changes.subscribe();
    let mut records = db.record_changes.subscribe();
    if !scope.allowed(&name) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let transport = &scope.turn.tools.servers[&name];
    let exchange = |token: String| {
        let mut req = scope.client.request(method.clone(), s(transport, "url"));
        for h in rows(transport, "headers") {
            let header = s(h, "name").to_ascii_lowercase();
            if !matches!(
                header.as_str(),
                "authorization" | "accept" | "content-type" | "origin" | "last-event-id"
            ) && !header.starts_with("mcp-")
            {
                req = req.header(header, s(h, "value"));
            }
        }
        for (k, v) in &headers {
            if matches!(k.as_str(), "content-type" | "accept" | "last-event-id")
                || k.as_str().starts_with("mcp-")
            {
                req = req.header(k, v);
            }
        }
        if method == Method::POST {
            req = req.body(body.clone());
        }
        req.bearer_auth(token).send()
    };
    let reply = {
        let mut blocked = Box::pin(async {
            loop {
                tokio::select! {
                    _=scope.cancel.cancelled()=>break,
                    _=conf.changed()=>{},
                    _=changes.changed()=>{},
                    _=records.changed()=>{},
                }
                if !scope.allowed(&name) {
                    break;
                }
            }
        });
        let send = async {
            let token = access(scope.turn.host.clone(), route, transport, None).await?;
            ensure!(scope.allowed(&name), "Route closed");
            let mut res = exchange(token.clone()).await?;
            if res.status() == 401 {
                let new = access(scope.turn.host.clone(), route, transport, Some(token)).await?;
                ensure!(scope.allowed(&name), "Route closed");
                res = exchange(new).await?;
            }
            Ok::<_, anyhow::Error>(res)
        };
        tokio::select! {biased;
            _=&mut blocked=>return StatusCode::FORBIDDEN.into_response(),
            result=tokio::time::timeout(Duration::from_secs(180),send)=>match result{
                Ok(Ok(r))=>r,_=>return StatusCode::BAD_GATEWAY.into_response()
            }
        }
    };
    if reply.status().is_redirection() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    if reply.status().is_success() {
        let mut sessions = route.sessions.lock().unwrap();
        if method == Method::DELETE {
            if let Some(id) = session {
                sessions.remove(&id);
            }
        } else if let Some(id) = reply
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            if id.len() > 512 || sessions.len() >= 64 && !sessions.contains(id) {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            sessions.insert(id.into());
        }
    }
    let mut answer = Response::builder()
        .status(reply.status())
        .header("cache-control", "no-store");
    for (k, v) in reply.headers() {
        if k == "content-type" || k.as_str().starts_with("mcp-") {
            answer = answer.header(k, v);
        }
    }
    if !scope.allowed(&name) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let stream = futures_util::stream::try_unfold(
        (reply, conf, changes, records, scope, name),
        |(mut reply, mut conf, mut changes, mut records, scope, name)| async move {
            loop {
                tokio::select! {biased;
                    _=scope.cancel.cancelled()=>return Ok(None),
                    _=conf.changed()=>{},
                    _=changes.changed()=>{},
                    _=records.changed()=>{},
                    chunk=reply.chunk()=>return Ok::<_,reqwest::Error>(chunk?.map(|bytes|(bytes,(reply,conf,changes,records,scope,name)))),
                }
                if !scope.allowed(&name) {
                    return Ok(None);
                }
            }
        },
    );
    answer.body(Body::from_stream(stream)).unwrap()
}
