//! Authenticated device hub proxy. Only the media and interaction paths
//! in the T3 device protocol are reachable. No cookies or host tickets are
//! forwarded to a simulator.
use super::*;
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{
        FromRequestParts, Request, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::{Message as Frame, client::IntoClientRequest};

pub(super) struct Target {
    pub url: url::Url,
    pub token: String,
    pub protocol: Option<String>,
}
pub(crate) fn routes() -> Router<Shared> {
    Router::new().route("/api/device-hub/{*path}", any(proxy))
}
fn allowed(path: &str, method: &Method, ws: bool) -> Option<&'static str> {
    let read = "orchestration:read";
    let write = "orchestration:operate";
    if ws {
        return match path {
            "/api/devices/ws" => Some(read),
            "/vendor/serve-sim/helper/ws" | "/vendor/serve-emu/ws" => Some(write),
            _ => None,
        };
    }
    let sim = "/vendor/serve-sim";
    let emu = "/vendor/serve-emu";
    let helper = path
        .strip_prefix("/vendor/serve-sim/helper/")
        .and_then(|rest| rest.split_once('/'))
        .filter(|(id, _)| {
            machine::identifier(id)
                && !matches!(*id, "." | "..")
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.:".contains(&c))
        })
        .map(|(_, tail)| tail);
    let ios = path.strip_prefix(sim).unwrap_or_default();
    let android = path.strip_prefix(emu).unwrap_or_default();
    if matches!(*method, Method::GET | Method::HEAD) {
        return (path == "/api/devices"
            || matches!(
                ios,
                "/api"
                    | "/api/screenshot"
                    | "/api/event-log"
                    | "/api/event-log/events"
                    | "/appstate"
            )
            || matches!(
                helper,
                Some(
                    "stream.mjpeg"
                        | "stream.avcc"
                        | "config"
                        | "health"
                        | "ax"
                        | "foreground"
                        | "panel/1/stream.avcc"
                        | "panel/3/stream.avcc"
                        | "webrtc/offer"
                        | "webrtc/close"
                )
            )
            || matches!(
                android,
                "/api"
                    | "/api/devices"
                    | "/api/screenshot"
                    | "/api/stream-mode"
                    | "/api/stream-settings"
                    | "/api/accessibility"
                    | "/api/fold"
                    | "/health"
            ))
        .then_some(read);
    }
    if !matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return None;
    }
    if matches!(
        android,
        "/api/stream-mode" | "/api/stream-settings" | "/api/fold"
    ) {
        return Some(write);
    }
    (ios == "/api/screenshot"
        || matches!(helper, Some("webrtc/offer" | "webrtc/close"))
        || matches!(
            android,
            "/webrtc/offer" | "/webrtc/close" | "/api/screenshot"
        ))
    .then_some(read)
}
async fn expired(host: Shared, session: auth::Session, cfg: Value) {
    let lifetime = (session.expires - time::OffsetDateTime::now_utc())
        .try_into()
        .unwrap_or_default();
    let mut settings = host.database.config_changes.subscribe();
    let changed = async {
        loop {
            settings.borrow_and_update();
            if host
                .database
                .settings()
                .ok()
                .and_then(|v| configured(&v, s(&cfg, "id")).ok())
                != Some(cfg.clone())
            {
                return;
            }
            if settings.changed().await.is_err() {
                return;
            }
        }
    };
    tokio::select! {_=host.shutdown.cancelled()=>{},_=session.revoked.cancelled()=>{},_=tokio::time::sleep(lifetime)=>{},_=changed=>{}}
}
async fn proxy(
    State(host): State<Shared>,
    session: Option<Extension<auth::Session>>,
    req: Request,
) -> Response {
    let (mut parts, body) = req.into_parts();
    let path = parts
        .uri
        .path()
        .strip_prefix("/api/device-hub")
        .unwrap_or_default()
        .to_owned();
    let ws = parts.headers.contains_key(header::UPGRADE);
    let Some(scope) = allowed(&path, &parts.method, ws) else {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    };
    let mut params = BTreeMap::new();
    for (key, value) in
        url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
    {
        if key.len() > 96
            || value.len() > 4096
            || params.len() >= 48
            || params
                .insert(key.into_owned(), value.into_owned())
                .is_some()
        {
            return StatusCode::BAD_REQUEST.into_response();
        }
    }
    let ticket = params.remove("wsTicket");
    let Some(session) = host.auth.socket(session, ticket.as_deref(), "media") else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !session.permits(scope) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let key = params.remove("hostId").unwrap_or_else(|| "local".into());
    params.retain(|k, _| {
        !matches!(
            k.to_ascii_lowercase().as_str(),
            "token" | "authorization" | "access_token" | "cookie" | "wsticket" | "hostid"
        )
    });
    let Ok(settings) = host.database.settings() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(cfg) = configured(&settings, &key) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if !ws
        && path.ends_with("/api/screenshot")
        && let Some(device) = params.get("device")
    {
        let request = json!({"hostId":key,"deviceId":device});
        return match agent::capture(&host, &settings, &request).await {
            Ok((_, png)) if session.active() => {
                ([(header::CONTENT_TYPE, "image/png")], png).into_response()
            }
            _ => StatusCode::BAD_GATEWAY.into_response(),
        };
    }
    let target = if is_remote(&cfg) {
        cloud::upstream(&host, &key, &path, &mut params).ok()
    } else if key == "local" {
        match host.devices.hubs.running(&host).await {
            Ok(Some(hub)) => url::Url::parse(&format!("{}{path}", hub.origin))
                .ok()
                .map(|url| Target {
                    url,
                    token: hub.token.clone(),
                    protocol: None,
                }),
            _ => None,
        }
    } else {
        None
    };
    let mut target = target;
    if let Some(t) = &mut target
        && !params.is_empty()
    {
        t.url.query_pairs_mut().extend_pairs(&params);
    }
    if ws {
        let Ok(upgrade) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        return upgrade.max_message_size(2 * 1024 * 1024).on_upgrade(
            move |mut socket| async move {
                let Ok(_guard) = auth::Auth::connection(&host, &session) else {
                    return;
                };
                let handler = async {
                    if let Some(target) = target {
                        let _ = relay(&mut socket, target).await;
                    } else if path == "/api/devices/ws" {
                        let _ = discovery(&host, &mut socket, &key).await;
                    } else {
                        let _ = socket.send(Message::Close(None)).await;
                    }
                };
                tokio::select! {_=expired(host.clone(),session,cfg)=>{},_=handler=>{}}
            },
        );
    }
    let end = expired(host.clone(), session, cfg);
    if let Some(target) = target {
        let mut request = match forward(&target, parts.method) {
            Ok(v) => v,
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        };
        if let Some(mime) = parts.headers.get(header::CONTENT_TYPE) {
            request = request.header(header::CONTENT_TYPE, mime.clone());
        }
        let Ok(data) = to_bytes(body, 2 * 1024 * 1024).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let Ok(res) = request.body(data).send().await else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let mut builder = Response::builder().status(res.status()).header(
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'",
        );
        if let Some(mime) = res.headers().get(header::CONTENT_TYPE) {
            builder = builder.header(header::CONTENT_TYPE, mime);
        }
        return builder
            .body(Body::from_stream(res.bytes_stream().take_until(end)))
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    }
    if path == "/api/devices" || path == "/vendor/serve-emu/api/devices" {
        return Json(inventory(&host, &key)).into_response();
    }
    if let Some(device) = path
        .strip_prefix("/vendor/serve-sim/helper/")
        .and_then(|v| v.strip_suffix("/stream.mjpeg"))
    {
        let input = json!({"hostId":key,"deviceId":device});
        let stream = futures_util::stream::unfold(
            (host, settings, input),
            |(host, settings, input)| async move {
                let (_, png) = agent::capture(&host, &settings, &input).await.ok()?;
                let frame = tokio::task::spawn_blocking(move || jpeg(png))
                    .await
                    .ok()?
                    .ok()?;
                tokio::time::sleep(Duration::from_millis(120)).await;
                Some((Ok::<_, std::io::Error>(frame), (host, settings, input)))
            },
        );
        return (
            [(
                header::CONTENT_TYPE,
                "multipart/x-mixed-replace; boundary=t3frame",
            )],
            Body::from_stream(stream.take_until(end)),
        )
            .into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}
fn forward(target: &Target, method: Method) -> Result<reqwest::RequestBuilder> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    Ok(client
        .request(method, target.url.clone())
        .bearer_auth(&target.token))
}
fn jpeg(png: Vec<u8>) -> Result<Bytes> {
    let img = image::load_from_memory(&png)?.to_rgb8();
    let mut out = b"--t3frame\r\nContent-Type: image/jpeg\r\n\r\n".to_vec();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&img)?;
    out.extend_from_slice(b"\r\n");
    Ok(out.into())
}
fn inventory(host: &Host, key: &str) -> Value {
    let cache = lock(&host.devices.cache);
    let devices = cache
        .devices
        .iter()
        .filter(|d| host_id(d) == key)
        .collect::<Vec<_>>();
    let sims=devices.iter().filter(|v|v["platform"]=="ios").map(|d|json!({"udid":d["id"],"name":d["name"],"state":if flag(d,"booted"){"Booted"}else{"Shutdown"},"runtime":d["version"]})).collect::<Vec<_>>();
    let emulators=devices.iter().filter(|v|v["platform"]=="android").map(|d|json!({"serial":d["id"],"name":d["name"],"booted":d["booted"],"physical":d["physical"]})).collect::<Vec<_>>();
    json!({"devices":devices,"simulators":sims,"emulators":emulators})
}
async fn discovery(host: &Host, client: &mut WebSocket, key: &str) -> Result<()> {
    let mut update = host.devices.updates.subscribe();
    loop {
        update.borrow_and_update();
        client
            .send(Message::Text(inventory(host, key).to_string().into()))
            .await?;
        loop {
            tokio::select! {
                changed=update.changed()=>{changed?;break;}
                incoming=client.recv()=>if !matches!(incoming,Some(Ok(Message::Ping(_)|Message::Pong(_)))){return Ok(());}
            }
        }
    }
}
async fn relay(client: &mut WebSocket, mut target: Target) -> Result<()> {
    let scheme = if target.url.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    target
        .url
        .set_scheme(scheme)
        .map_err(|_| anyhow!("Invalid hub URL"))?;
    let mut request = target.url.as_str().into_client_request()?;
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", target.token).parse()?,
    );
    if let Some(protocol) = target.protocol {
        request
            .headers_mut()
            .insert(header::SEC_WEBSOCKET_PROTOCOL, protocol.parse()?);
    }
    let (mut hub, _) = tokio::time::timeout(
        Duration::from_secs(12),
        tokio_tungstenite::connect_async(request),
    )
    .await??;
    loop {
        tokio::select! {
            next=client.recv()=>match next{
                Some(Ok(Message::Text(text)))=>hub.send(Frame::Text(text.to_string().into())).await?,
                Some(Ok(Message::Binary(bytes)))=>hub.send(Frame::Binary(bytes)).await?,
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>continue,
                _=>break
            },
            next=hub.next()=>match next{
                Some(Ok(Frame::Text(text)))=>client.send(Message::Text(text.to_string().into())).await?,
                Some(Ok(Frame::Binary(bytes)))=>client.send(Message::Binary(bytes)).await?,
                Some(Ok(Frame::Ping(_)|Frame::Pong(_)))=>continue,
                _=>break
            }
        }
    }
    Ok(())
}

fn commands(v: &Value, android: bool) -> Result<Vec<String>> {
    let n = |name: &str| -> Result<String> {
        Ok(v[name]
            .as_u64()
            .filter(|v| *v <= 65_535)
            .context("Invalid touch coordinate")?
            .to_string())
    };
    let mut args = Vec::new();
    if android {
        args.push("input".into());
    }
    match s(v, "type") {
        "tap" => args.extend([
            if android {
                "tap".into()
            } else {
                "press".into()
            },
            n("x")?,
            n("y")?,
        ]),
        "swipe" => {
            let duration = v["duration"]
                .as_u64()
                .unwrap_or(280)
                .clamp(10, 5000)
                .to_string();
            args.extend([
                "swipe".to_owned(),
                n("x")?,
                n("y")?,
                n("endX")?,
                n("endY")?,
                duration,
            ]);
        }
        "key" => {
            let key = required(v, "key")?;
            let code = match key {
                "home" => "3",
                "back" => "4",
                "enter" => "66",
                "delete" => "67",
                "menu" => "82",
                "volumeUp" => "24",
                "volumeDown" => "25",
                _ => bail!("Unknown device key"),
            };
            if android {
                args.extend(["keyevent".into(), code.into()]);
            } else if matches!(key, "back" | "home") {
                args.push(key.into());
            } else {
                args.extend(["press".into(), key.into()]);
            }
        }
        "text" => {
            let text = required(v, "text")?;
            ensure!(
                text.len() <= 4096 && !text.chars().any(char::is_control),
                "Invalid device text"
            );
            if android {
                args.extend(["text".into(), text.replace(' ', "%s")]);
            } else {
                args.extend(["type".into(), "--".into(), text.into()]);
            }
        }
        _ => bail!("Unknown device input"),
    }
    Ok(args)
}
pub(super) async fn interact(host: &Shared, settings: &Value, input: &Value) -> Result<Value> {
    ensure!(active_session(host, input), "Device session closed");
    let (cfg, dev) = identify(host, settings, input).await?;
    ensure!(flag(&dev, "booted"), "Device is not running");
    let android = dev["platform"] == "android" && !is_remote(&cfg);
    let cmd = commands(input, android)?;
    if is_remote(&cfg) {
        cloud::send_input(host, &dev, cmd).await?;
    } else {
        let m = machine::Machine::new(host, &cfg)?;
        tokio::task::spawn_blocking(move || -> Result<()> {
            let device = s(&dev, "id");
            let mut args = cmd.iter().map(String::as_str).collect::<Vec<_>>();
            if android {
                m.shell(device, &args)?;
            } else {
                let tool =
                    tools::agent(&m).context("Install agent-device to control the simulator")?;
                let session = format!("t3-panel-{}", &crate::digest(device)[..16]);
                if !matches!(args[0], "open" | "home" | "back") {
                    let _ = m.text(
                        &tool,
                        &[
                            "open",
                            "--platform",
                            "ios",
                            "--udid",
                            device,
                            "--session",
                            &session,
                        ],
                    );
                }
                args.extend(["--platform", "ios", "--udid", device, "--session", &session]);
                m.text(&tool, &args)?;
            }
            Ok(())
        })
        .await??;
    }
    Ok(Value::Null)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_permissions_are_specific_to_the_route() {
        assert_eq!(
            allowed("/vendor/serve-sim/helper/ws", &Method::GET, true),
            Some("orchestration:operate")
        );
        assert_eq!(
            allowed("/vendor/serve-emu/api/fold", &Method::GET, false),
            Some("orchestration:read")
        );
        assert_eq!(
            allowed("/vendor/serve-emu/api/fold", &Method::POST, false),
            Some("orchestration:operate")
        );
        for path in [
            "/vendor/serve-sim/helper/../health",
            "/vendor/serve-sim/helper/a%2f../config",
            "/vendor/serve-emu/api/boot",
            "/secrets",
        ] {
            assert!(allowed(path, &Method::GET, false).is_none());
        }
    }
    #[test]
    fn typed_touch_events_reject_commands() {
        assert_eq!(
            commands(&json!({"type":"tap","x":0,"y":304}), true).unwrap(),
            ["input", "tap", "0", "304"]
        );
        assert!(commands(&json!({"type":"key","key":"back && id"}), true).is_err());
        assert!(commands(&json!({"type":"swipe","x":-1,"y":2}), true).is_err());
    }
}
