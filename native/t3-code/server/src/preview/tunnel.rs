//! Forward one developer preview to an authenticated terminal operator.
//! Both endpoints are bounded and drop together on revocation or shutdown.
use super::*;
use axum::{
    Extension,
    extract::{
        Query, State as HostState,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Params {
    port: u16,
    ws_ticket: Option<String>,
}
impl Preview {
    pub(crate) fn close_tunnels(&self) {
        let previous = std::mem::take(&mut *lock(&self.tunnels));
        previous.cancel();
    }
}

fn disabled() -> Response {
    (
        StatusCode::FORBIDDEN,
        [("x-t3-tunnel-disabled", "1")],
        "The preview tunnel is disabled",
    )
        .into_response()
}
fn refused(status: StatusCode) -> Response {
    (
        status,
        [("x-t3-tunnel-port-refused", "1")],
        "This port is unavailable for preview",
    )
        .into_response()
}
async fn loopback(port: u16) -> Option<TcpStream> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let timeout = Duration::from_secs(5);
    if let Ok(Ok(socket)) =
        tokio::time::timeout(timeout, TcpStream::connect((Ipv4Addr::LOCALHOST, port))).await
    {
        return Some(socket);
    }
    tokio::time::timeout(timeout, TcpStream::connect((Ipv6Addr::LOCALHOST, port)))
        .await
        .ok()?
        .ok()
}
pub(super) async fn upgrade(
    HostState(host): HostState<Shared>,
    session: Option<Extension<auth::Session>>,
    shutdown: Option<Extension<CancellationToken>>,
    Query(query): Query<Params>,
    ws: WebSocketUpgrade,
) -> Response {
    let port = query.port;
    if port == 0 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(session) = host
        .auth
        .socket(session, query.ws_ticket.as_deref(), "media")
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !session.permits("terminal:operate") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let disabled_token = lock(&host.preview.tunnels).clone();
    if !crate::policy::allowed("previewTunnel")
        || !host
            .database
            .settings()
            .is_ok_and(|s| s.get("enablePreviewTunnel").is_none_or(|v| v == true))
    {
        return disabled();
    }
    if [host.connection_origin(), host.hooks.origin()]
        .into_iter()
        .flatten()
        .any(|origin| {
            Url::parse(&origin)
                .ok()
                .and_then(|u| u.port_or_known_default())
                == Some(port)
        })
    {
        return refused(StatusCode::FORBIDDEN);
    }
    let Ok(limit) = host.preview.ports.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let stop = shutdown
        .map(|v| v.0)
        .unwrap_or_else(|| host.shutdown.clone());
    let upstream = tokio::select! {
        _=disabled_token.cancelled()=>return disabled(),
        _=session.revoked.cancelled()=>return StatusCode::UNAUTHORIZED.into_response(),
        _=stop.cancelled()=>return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        result=loopback(port)=>result,
    };
    let Some(upstream) = upstream else {
        return refused(StatusCode::NOT_FOUND);
    };
    if !session.active() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if disabled_token.is_cancelled() {
        return disabled();
    }
    ws.max_message_size(1024 * 1024)
        .max_frame_size(1024 * 1024)
        .on_upgrade(move |socket| async move {
            let _limit = limit;
            let Ok(_live) = auth::Auth::connection(&host, &session) else {
                return;
            };
            let lifetime = (session.expires - time::OffsetDateTime::now_utc())
                .try_into()
                .unwrap_or_default();
            tokio::select! {
                _=disabled_token.cancelled()=>{},
                _=session.revoked.cancelled()=>{},
                _=stop.cancelled()=>{},
                _=tokio::time::sleep(lifetime)=>{},
                _=pump(socket,upstream)=>{},
            }
        })
}
async fn pump(socket: WebSocket, server: TcpStream) {
    let (mut write, mut read) = socket.split();
    let (mut source, mut target) = server.into_split();
    let receive = async {
        while let Some(Ok(frame)) = read.next().await {
            let data = match frame {
                Message::Binary(data) => data,
                Message::Text(text) => text.into(),
                Message::Close(_) => break,
                _ => continue,
            };
            if target.write_all(&data).await.is_err() {
                break;
            }
        }
    };
    let send = async {
        let mut buffer = vec![0; 64 * 1024];
        while let Ok(n) = source.read(&mut buffer).await {
            if n == 0
                || write
                    .send(Message::Binary(buffer[..n].to_vec().into()))
                    .await
                    .is_err()
            {
                break;
            }
        }
    };
    tokio::select! {_=send=>{},_=receive=>{}}
}
