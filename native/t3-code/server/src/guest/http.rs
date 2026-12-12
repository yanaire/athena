use super::*;
use crate::server::Origin;
use axum::{
    Extension, Json, Router,
    body::to_bytes,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/guest/redeem", post(dispatch))
        .route("/api/guest/messages", post(dispatch))
        .route("/api/guest/session", get(dispatch))
        .route("/api/guest/stream", get(dispatch))
        .route("/api/guest/render", get(dispatch))
        .route("/api/guest/item", get(dispatch))
        .route("/api/guest/history", get(dispatch))
        .route("/api/guest/command-output", get(dispatch))
        .route("/api/guest/attachment", get(dispatch))
        .route("/api/guest/media", get(dispatch))
        .layer(DefaultBodyLimit::max(FILE_LIMIT + 128 * 1024))
}
fn error(reason: &str) -> Response {
    let (status, key, message) = match reason {
        "bad_request" => (400, "invalid", "The request was not valid."),
        "invalid" => (403, "invalid", "This guest link is not valid."),
        "inactive" => (403, "inactive", "This guest link is no longer active."),
        "used" => (409, "used", "This guest link was already used."),
        "stale_page" => (409, "stale_page", "Reload this page to continue."),
        "empty" => (400, "empty", "Write a message or attach a file."),
        "busy" => (
            409,
            "busy",
            "Wait for the owner to answer your earlier messages.",
        ),
        "files_busy" => (
            409,
            "files_busy",
            "Wait for the owner to review your files.",
        ),
        "too_large" => (
            400,
            "too_large",
            "Use at most 4,000 characters and 10 MB of files.",
        ),
        "unsupported_file" => (400, "unsupported_file", "This file cannot be attached."),
        "too_many_files" => (400, "too_many_files", "Attach up to four files."),
        "rejected" => (409, "rejected", "The owner’s server rejected this request."),
        _ => (403, "unavailable", "This item is not available."),
    };
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"reason":key,"message":message})),
    )
        .into_response()
}
fn cookie<'a>(headers: &'a HeaderMap, key: &str) -> Result<&'a str> {
    let label = format!("t3_guest_{key}");
    let mut tokens = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|v| v.trim().split_once('='))
        .filter_map(|(name, v)| (name == label).then_some(v));
    let token = tokens.next().context("invalid")?;
    ensure!(tokens.next().is_none(), "invalid");
    Ok(token)
}
async fn dispatch(
    State(host): State<Shared>,
    Extension(Origin(origin)): Extension<Origin>,
    Query(params): Query<HashMap<String, String>>,
    req: Request,
) -> Response {
    handle(host, &origin, &params, req)
        .await
        .unwrap_or_else(|e| error(&e.to_string()))
}
async fn handle(
    host: Shared,
    origin: &str,
    params: &HashMap<String, String>,
    req: Request,
) -> Result<Response> {
    let name = |key: &str| {
        params
            .get(key)
            .map(String::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 8192)
            .context("bad_request")
    };
    let hostname = host.connect.hostname().context("inactive")?;
    ensure!(origin == format!("https://{hostname}"), "inactive");
    let operation = req.uri().path().rsplit('/').next().context("bad_request")?;
    if operation == "redeem" {
        let bytes = to_bytes(req.into_body(), 64 * 1024)
            .await
            .context("bad_request")?;
        let input = serde_json::from_slice(&bytes).context("bad_request")?;
        let (id, token) = redeem(&host, hostname, &input)?;
        let set = format!(
            "t3_guest_{id}={token}; Path=/api/guest; Secure; HttpOnly; SameSite=Strict; Max-Age=86400"
        );
        return Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, set)]).into_response());
    }
    let key = name("share")?;
    let guest = Guest::session(&host, hostname, key, cookie(req.headers(), key)?)?;
    let p = guest.read(&host)?;
    match operation {
        "session" => Ok(StatusCode::NO_CONTENT.into_response()),
        "messages" => {
            drop(p);
            if req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("application/json"))
            {
                let data = to_bytes(req.into_body(), 64 * 1024)
                    .await
                    .context("bad_request")?;
                let obj: Value = serde_json::from_slice(&data).context("bad_request")?;
                ensure!(obj["shareId"] == key, "bad_request");
                guest.submit(&host, obj["text"].as_str().context("bad_request")?, &[])?;
            } else {
                let form = Multipart::from_request(req, &host)
                    .await
                    .context("bad_request")?;
                files::upload(&host, &guest, form).await?;
            }
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        "stream" | "command-output" => {
            let stop = req
                .extensions()
                .get::<CancellationToken>()
                .cloned()
                .unwrap_or_else(|| host.shutdown.clone());
            let command = if operation == "command-output" {
                Some(name("item")?.to_owned())
            } else {
                None
            };
            let compact_turn_items =
                operation == "stream" && params.get("compactTurnItems").is_some_and(|v| v == "1");
            view::stream(host, guest, stop, &p, command, compact_turn_items)
        }
        "history" => Ok(Json(view::history(&host, &guest, name("cursor")?)?).into_response()),
        "item" => {
            let mut item = view::item(&p, name("item")?)?.clone();
            view::hide_body(&mut item);
            Ok(Json(json!({"item":item})).into_response())
        }
        "render" => files::render(&host, &p, name("item")?),
        "attachment" => files::attachment(&host, &p, name("id")?),
        "media" => files::media(&host, &p, name("path")?),
        _ => bail!("bad_request"),
    }
}
