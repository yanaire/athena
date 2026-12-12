use super::*;
use crate::server::Origin;
use axum::{
    Extension, Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, Request, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use std::collections::HashMap;
use tokio::sync::mpsc;

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/voice/synthesis/audio", get(audio))
        .route(cloud::CALLBACK, get(callback))
        .route("/api/voice/{*action}", get(endpoint).post(endpoint))
        .route("/ws/voice", get(upgrade))
        .layer(DefaultBodyLimit::disable())
}

fn failure(status: StatusCode, tag: &str, code: &str, field: &str, reason: &str) -> Response {
    (
        status,
        Json(json!({"_tag":tag,"code":code,field:reason,"traceId":crate::id()})),
    )
        .into_response()
}
fn invalid(reason: &str) -> Response {
    failure(
        StatusCode::BAD_REQUEST,
        "EnvironmentRequestInvalidError",
        "invalid_request",
        "reason",
        reason,
    )
}
fn forbidden(scope: &str) -> Response {
    failure(
        StatusCode::FORBIDDEN,
        "EnvironmentScopeRequiredError",
        "insufficient_scope",
        "requiredScope",
        scope,
    )
}
fn failed(path: &str, error: anyhow::Error) -> Response {
    if let Some(cloud::Failure(reason)) = error.downcast_ref::<cloud::Failure>() {
        let provider = path.split('/').nth(1).unwrap_or("");
        let body = if path.contains("sign-in") {
            json!({"_tag":"OpenRouterSignInError","reason":reason})
        } else {
            json!({"_tag":if path.starts_with("synthesis/"){"SpeechSynthesisError"}else{"CloudSpeechError"},"provider":provider,"reason":reason})
        };
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response();
    }
    let msg = error.to_string();
    if msg.contains("busy") || msg.contains("in progress") {
        invalid("speech_busy")
    } else if msg.contains("model") || msg.contains("voice first") {
        invalid("invalid_command")
    } else if msg.contains("audio") || msg.contains("sample") {
        invalid("invalid_audio")
    } else {
        invalid("invalid_command")
    }
}

async fn endpoint(
    State(host): State<Shared>,
    Path(action): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    session: Option<Extension<Session>>,
    request: Request,
) -> Response {
    let Some(Extension(session)) = session else {
        return failure(
            StatusCode::UNAUTHORIZED,
            "EnvironmentAuthInvalidError",
            "auth_invalid",
            "reason",
            "missing_credential",
        );
    };
    let is_get = matches!(
        action.as_str(),
        "models" | "status" | "cloud/keys" | "cloud/openrouter/models"
    ) || action.starts_with("synthesis/") && action.ends_with("/models");
    if is_get != (request.method() == "GET") {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let scope = if modifies(&action) {
        "settings:write"
    } else {
        "orchestration:operate"
    };
    if !session.permits(scope) {
        return forbidden(scope);
    }
    if action.ends_with("/link") && !session.permits("filesystem:read") {
        return forbidden("filesystem:read");
    }
    let recording =
        action == "transcribe" || action.starts_with("cloud/") && action.ends_with("/transcribe");
    let limit = if recording {
        4 * MAX_SAMPLES + 300004
    } else {
        1024 * 1024
    };
    let Ok(bytes) = axum::body::to_bytes(request.into_body(), limit).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let future = async {
        if recording {
            let (options, pcm) =
                recognize::decode(&bytes).map_err(|_| anyhow::anyhow!("Invalid audio"))?;
            let provider = if action == "transcribe" {
                "local"
            } else {
                action.split('/').nth(1).context("Invalid provider")?
            };
            let model = query.get("model").map_or("", String::as_str);
            let text = dictate(&host, provider, model, &options, &pcm).await?;
            return Ok(json!({"text":text}));
        }
        let input: Value = if is_get {
            json!(query)
        } else if bytes.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&bytes)?
        };
        if action.ends_with("/key")
            && input["key"].is_object()
            && !session.permits("providers:manage")
        {
            bail!("providers:manage");
        }
        call(&host, Some(&session), &action, &input).await
    };
    tokio::select! {
        _=session.revoked.cancelled()=>StatusCode::UNAUTHORIZED.into_response(),
        _=host.shutdown.cancelled()=>StatusCode::SERVICE_UNAVAILABLE.into_response(),
        result=future=>match result{
            Ok(Value::Null)=>StatusCode::NO_CONTENT.into_response(),
            Ok(value)=>Json(value).into_response(),
            Err(error) if error.to_string()=="providers:manage"=>forbidden("providers:manage"),
            Err(error)=>failed(&action,error),
        }
    }
}
async fn callback(
    State(host): State<Shared>,
    Extension(Origin(origin)): Extension<Origin>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ok = if let (Some(state), Some(code)) = (q.get("state"), q.get("code")) {
        host.voice
            .login
            .finish(&host, state, code, None, Some(&origin))
            .await
            .is_ok()
    } else {
        false
    };
    let message = if ok {
        "OpenRouter에 연결했습니다. 이 창을 닫고 T3 Code로 돌아가세요."
    } else {
        "인증에 실패했습니다. T3 Code에서 다시 시도하세요."
    };
    (if ok{StatusCode::OK}else{StatusCode::BAD_REQUEST},
        [("cache-control","no-store"),("content-security-policy","default-src 'none'; frame-ancestors 'none'"),("referrer-policy","no-referrer")],
        Html(format!("<!doctype html><html lang=\"ko\"><meta charset=utf-8><title>T3 Code</title><p>{message}</p></html>"))).into_response()
}
async fn audio(State(host): State<Shared>, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some(job) = q.get("token").and_then(|token| host.voice.jobs.get(token)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let at = q
        .get("at")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.);
    (
        [
            ("content-type", "audio/mpeg"),
            ("cache-control", "private, no-store, no-transform"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
        ],
        job.audio(at),
    )
        .into_response()
}

async fn upgrade(
    State(host): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
    session: Option<Extension<Session>>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(session) = host
        .auth
        .socket(session, q.get("wsTicket").map(String::as_str), "media")
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !session.permits("orchestration:operate") {
        return forbidden("orchestration:operate");
    }
    ws.max_message_size(301024).max_frame_size(301024).on_upgrade(move|socket|async move{
        let (mut socket,reader)=socket.split();
        let (input,packets)=mpsc::channel(64);
        tokio::select!{
            _=host.shutdown.cancelled()=>{},
            _=session.revoked.cancelled()=>{},
            _=receive(reader,input)=>{},
            result=tokio::time::timeout(Duration::from_secs(630),stream(&host,&session,&mut socket,packets))=>{
                if !matches!(result,Ok(Ok(()))){
                    let message=if matches!(result,Ok(Err(ref e)) if e.to_string().contains("busy")){"Speech engine busy"}else{"Speech recognition failed. Check your model and microphone."};
                    let _=send(&mut socket,json!({"type":"error","message":message})).await;
                }
            }
        }
        let _=socket.send(Message::Close(None)).await;
    })
}
// Do not keep a speech lease alive while loading or decoding after the
// recorder has been cancelled. Bound queued frames during model startup.
async fn receive(mut reader: SplitStream<WebSocket>, input: mpsc::Sender<Message>) {
    while let Some(Ok(packet)) = reader.next().await {
        match packet {
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => continue,
            msg => {
                if input.send(msg).await.is_err() {
                    break;
                }
            }
        }
    }
}
async fn send(socket: &mut SplitSink<WebSocket, Message>, value: Value) -> Result<()> {
    socket.send(Message::Text(value.to_string().into())).await?;
    Ok(())
}
async fn stream(
    host: &Shared,
    session: &Session,
    socket: &mut SplitSink<WebSocket, Message>,
    mut packets: mpsc::Receiver<Message>,
) -> Result<()> {
    let mut current = None;
    while let Some(message) = tokio::time::timeout(Duration::from_secs(45), packets.recv()).await? {
        ensure!(session.active(), "Expired session");
        match message {
            Message::Text(raw) => {
                let msg: Value = serde_json::from_str(&raw)?;
                match required(&msg, "type")? {
                    "start" if current.is_none() => {
                        current =
                            Some(recognize::Stream::open(host, msg["options"].clone()).await?);
                        send(socket, json!({"type":"ready"})).await?;
                    }
                    "finish" => {
                        let text = current
                            .take()
                            .context("Missing speech stream")?
                            .finish()
                            .await?;
                        send(socket, json!({"type":"finished","text":text})).await?;
                        break;
                    }
                    _ => bail!("Invalid speech command"),
                }
            }
            Message::Binary(raw) => {
                ensure!(raw.len() <= 64000, "Voice packet too large");
                let pcm = recognize::pcm(&raw)?;
                if let Some(update) = current
                    .as_mut()
                    .context("Start speech first")?
                    .feed(&pcm)
                    .await?
                {
                    send(socket, update).await?;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    Ok(())
}
