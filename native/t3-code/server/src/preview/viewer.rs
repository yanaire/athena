//! One screencast per tab. A slow consumer only retains the latest JPEG.
//! Control and dialog events do not wait for frame acknowledgements.
use super::*;
use axum::{
    Extension, Router,
    body::Bytes,
    extract::{
        Query, State as HostState,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use tokio::sync::{mpsc, watch};
mod recovery;

#[derive(Default)]
pub(super) struct Frames {
    active: AsyncMutex<bool>,
    pub tx: watch::Sender<Option<Bytes>>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Viewer {
    #[serde(skip)]
    native: bool,
    interactive: Option<bool>,
    paused: bool,
    max_width: Option<u64>,
    max_height: Option<u64>,
    quality: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Params {
    thread_id: String,
    tab_id: String,
    ws_ticket: Option<String>,
    interactive: Option<bool>,
    paused: Option<bool>,
    max_width: Option<u64>,
    max_height: Option<u64>,
    quality: Option<u64>,
}

pub enum BrowserEvent {
    Image(Bytes),
    Message(Value),
}
pub struct BrowserView {
    pub input: mpsc::Sender<Value>,
    pub output: mpsc::Receiver<BrowserEvent>,
}

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/preview/tunnel", get(tunnel::upgrade))
        .route("/api/preview-stream/ws", get(upgrade))
        .merge(files::routes())
}

async fn upgrade(
    HostState(host): HostState<Shared>,
    session: Option<Extension<auth::Session>>,
    Query(args): Query<Params>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(session) = host
        .auth
        .socket(session, args.ws_ticket.as_deref(), "media")
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !session.permits("orchestration:read") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let options = Viewer {
        native: false,
        interactive: Some(args.interactive != Some(false) && session.permits("preview:operate")),
        paused: args.paused.unwrap_or(false),
        max_width: args.max_width,
        max_height: args.max_height,
        quality: args.quality,
    };
    ws.max_message_size(1024 * 1024)
        .on_upgrade(move |mut socket| async move {
            let Ok(_live) = auth::Auth::connection(&host, &session) else {
                return;
            };
            let Ok(tab) = host.preview.lookup(&args.thread_id, &args.tab_id) else {
                let _ = socket
                    .send(Message::Close(Some(CloseFrame {
                        code: 4404,
                        reason: "Tab closed".into(),
                    })))
                    .await;
                return;
            };
            let lifetime = (session.expires - time::OffsetDateTime::now_utc())
                .try_into()
                .unwrap_or_default();
            tokio::select! {
                _=session.revoked.cancelled()=>{},
                _=host.shutdown.cancelled()=>{},
                _=tokio::time::sleep(lifetime)=>{},
                _=transport(host.clone(),tab,options,session.id.clone(),socket)=>{}
            }
        })
}

async fn transport(
    host: Shared,
    tab: Arc<Tab>,
    options: Viewer,
    session: String,
    mut socket: WebSocket,
) {
    let Ok(mut view) = connect(host, tab, options, Some(session)) else {
        return;
    };
    loop {
        tokio::select! {
            event=view.output.recv()=>{
                let msg=match event{
                    Some(BrowserEvent::Image(bytes))=>Message::Binary(bytes),
                    Some(BrowserEvent::Message(body))=>Message::Text(body.to_string().into()),
                    None=>{let _=socket.send(Message::Close(Some(CloseFrame{code:4404,reason:"Tab closed".into()}))).await;break;}
                };
                if socket.send(msg).await.is_err(){break;}
            }
            frame=socket.recv()=>{
                let data=match frame{
                    Some(Ok(Message::Binary(bytes)))=>serde_json::from_slice(&bytes),
                    Some(Ok(Message::Text(text)))=>serde_json::from_str(text.as_str()),
                    Some(Ok(Message::Ping(_)|Message::Pong(_)))=>continue,
                    _=>break,
                };
                if let Ok(v)=data&&view.input.try_send(v).is_err(){break;}
            }
        }
    }
}

impl Viewer {
    fn desktop() -> Self {
        Self {
            native: true,
            ..Self::default()
        }
    }
}
impl crate::Workspace {
    pub fn browser_view(&self, thread: &str, tab: &str) -> Result<BrowserView> {
        let tab = self.0.preview.lookup(thread, tab)?;
        connect(self.0.clone(), tab, Viewer::desktop(), None)
    }
    pub fn browser_changes(&self) -> broadcast::Receiver<Value> {
        self.0.preview.changes.subscribe()
    }
}
pub(super) fn embedded(host: Shared, tab: Arc<Tab>) -> Result<BrowserView> {
    connect(
        host,
        tab,
        Viewer {
            max_width: Some(2500),
            max_height: Some(2400),
            quality: Some(95),
            ..Viewer::default()
        },
        None,
    )
}
fn connect(
    host: Shared,
    tab: Arc<Tab>,
    settings: Viewer,
    session: Option<String>,
) -> Result<BrowserView> {
    tab.page()?;
    let (input, queue) = mpsc::channel(128);
    let (output, events) = mpsc::channel(8);
    tokio::spawn(async move {
        if let Err(error) = pump(host, tab, settings, session, queue, output.clone()).await {
            let _ = output
                .send(BrowserEvent::Message(
                    json!({"type":"error","message":error.to_string()}),
                ))
                .await;
        }
    });
    Ok(BrowserView {
        input,
        output: events,
    })
}

pub(super) async fn frames(
    tab: &Arc<Tab>,
    width: u64,
    height: u64,
    quality: u64,
) -> Result<watch::Receiver<Option<Bytes>>> {
    let receiver = tab.frames.tx.subscribe();
    let mut started = tab.frames.active.lock().await;
    if !*started {
        for retry in 0..=4 {
            match tab.page()?.call("Page.startScreencast",json!({"format":"jpeg","maxWidth":width.clamp(240,7680),
                "maxHeight":height.clamp(240,4320),"quality":quality.clamp(1,100),"everyNthFrame":1})).await{
                Ok(_)=>break,
                Err(error) if retry<4&&error.to_string().contains("Not attached to an active page")=>{
                    tokio::time::sleep(Duration::from_millis(30<<retry)).await;
                }
                Err(error)=>return Err(error)
            }
        }
        // Chromium can leave a static or occluded tab without a first
        // compositing pass. Seed the stream with the current surface.
        // Never hold up control while a page is navigating. The first
        // compositor request can be lost when its document is replaced.
        let seed = Arc::downgrade(tab);
        tokio::spawn(async move {
            for delay in [50, 175, 400, 800, 1500] {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let Some(tab) = seed.upgrade() else { break };
                if tab.frames.tx.borrow().is_some()
                    || tab.frames.tx.receiver_count() == 0
                    || tab.closed.is_cancelled()
                {
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(650), refresh(&tab)).await;
            }
        });
        *started = true;
        let weak = Arc::downgrade(tab);
        let tx = tab.frames.tx.clone();
        let cancel = tab.closed.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {_=cancel.cancelled()=>return,_=tx.closed()=>{}}
                let Some(tab) = weak.upgrade() else {
                    break;
                };
                let mut active = tab.frames.active.lock().await;
                if tx.receiver_count() > 0 {
                    continue;
                }
                *active = false;
                if let Some(page) = &tab.page {
                    let _ = page.call("Page.stopScreencast", json!({})).await;
                }
                tx.send_replace(None);
                break;
            }
        });
    }
    Ok(receiver)
}
pub(super) async fn refresh(tab: &Tab) -> Result<()> {
    if tab.frames.tx.receiver_count() > 0 && lock(&tab.data).dialog.is_null() {
        let image = tokio::time::timeout(
            Duration::from_secs(2),
            tab.page()?.capture("jpeg", json!({"quality":86})),
        )
        .await
        .context("Page is loading")??;
        tab.frames
            .tx
            .send_replace(Some(Bytes::from(STANDARD.decode(image)?)));
    }
    Ok(())
}
pub(super) async fn image(tab: &Tab, params: &Value) -> Result<()> {
    tab.page()?
        .call(
            "Page.screencastFrameAck",
            json!({"sessionId":params["sessionId"]}),
        )
        .await?;
    if tab.frames.tx.receiver_count() > 0 {
        let bytes = STANDARD.decode(required(params, "data")?)?;
        if bytes.len() <= 8 * 1024 * 1024 {
            tab.frames.tx.send_replace(Some(Bytes::from(bytes)));
        }
    }
    Ok(())
}

struct Lease(Arc<Tab>, String);
impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.0.data).viewers.remove(&self.1);
        self.0.release(&self.1);
    }
}

fn viewport(tab: &Tab) -> Value {
    let state = lock(&tab.data);
    let (w, h) = navigation::size(&state.snapshot["viewport"], state.fill);
    json!({"type":"viewport","width":w,"height":h})
}

async fn pump(
    host: Shared,
    tab: Arc<Tab>,
    options: Viewer,
    session: Option<String>,
    mut incoming: mpsc::Receiver<Value>,
    out: mpsc::Sender<BrowserEvent>,
) -> Result<()> {
    let owner = id();
    lock(&tab.data).viewers.insert(owner.clone(), session);
    let _lease = Lease(tab.clone(), owner.clone());
    let enabled = options.interactive != Some(false);
    let mut events = tab.notifications.subscribe();
    if lock(&tab.data).inline {
        tab.claim(&owner, false)?;
    }
    let mut repair = recovery::Repair::default();
    let mut paused = options.paused;
    let mut pending = false;
    let mut size = viewport(&tab);
    let post = |v| out.send(BrowserEvent::Message(v));
    out.send(BrowserEvent::Message(tab.control(&owner, enabled)))
        .await?;
    post(size.clone()).await?;
    let saved = lock(&tab.data)
        .downloads
        .iter()
        .map(files::notice)
        .collect::<Vec<_>>();
    for notice in saved {
        post(notice).await?;
    }
    let start = || {
        frames(
            &tab,
            options.max_width.unwrap_or(1920),
            options.max_height.unwrap_or(1200),
            options.quality.unwrap_or(80),
        )
    };
    let mut frames = if paused {
        None
    } else {
        let mut rx = start().await?;
        rx.mark_changed();
        Some(rx)
    };
    let (send, mut actions) = mpsc::channel::<Value>(96);
    let mut requests = tokio::task::JoinSet::new();
    let (app, target, controller, channel) =
        (host.clone(), tab.clone(), owner.clone(), out.clone());
    requests.spawn(async move {
        while let Some(msg) = actions.recv().await {
            match input::viewer(&app, &target, &controller, &msg).await {
                Ok(Some(reply)) => {
                    let _ = channel.send(BrowserEvent::Message(reply)).await;
                }
                Err(error) => {
                    let _ = channel
                        .send(BrowserEvent::Message(
                            json!({"type":"error","message":error.to_string()}),
                        ))
                        .await;
                }
                _ => {}
            }
        }
    });
    loop {
        tokio::select! {
            biased;
            _=host.shutdown.cancelled()=>break,
            _=tab.closed.cancelled()=>break,
            _=out.closed()=>break,
            msg=incoming.recv()=>{
                let Some(msg)=msg else{break;};
                match s(&msg,"type"){
                    "ack"=>pending=false,
                    "pause"=>{paused=true;frames=None;pending=false;repair=Default::default();}
                    "resume"=>if paused{
                        paused=false;
                        let mut rx=start().await?;
                        rx.mark_changed();
                        frames=Some(rx);
                        if options.native{repair.changed(&tab,&owner);}
                    },
                    "takeControl"|"releaseControl"|"dialog" if enabled=>{
                        if let Some(answer)=input::viewer(&host,&tab,&owner,&msg).await?{post(answer).await?;}
                    }
                    _ if enabled&&tab.owns(&owner)=>{send.try_send(msg).map_err(|_|anyhow::anyhow!("Too many input events"))?;}
                    _=>{}
                }
            }
            event=events.recv()=>{
                if options.native && !paused && event.as_ref().ok().is_none_or(|v| matches!(s(v,"type"),"control"|"viewport")) {
                    repair.changed(&tab,&owner);
                }
                match event{
                Ok(v) if v["type"]=="control"=>post(tab.control(&owner,enabled)).await?,
                Ok(v) if v["type"]=="fileChooser"&&!tab.owns(&owner)=>{},
                Ok(v)=>post(v).await?,
                Err(broadcast::error::RecvError::Lagged(_))=>post(tab.control(&owner,enabled)).await?,
                Err(_)=>break,
                }
            },
            result=async{frames.as_mut().unwrap().changed().await},if frames.is_some()&&!pending=>{
                result?;
                let current=viewport(&tab);
                if current!=size{post(current.clone()).await?;size=current;}
                let image=frames.as_mut().unwrap().borrow_and_update().clone();
                if let Some(data)=image && (!options.native || repair.forward(&tab,&owner,&data)){
                    out.send(BrowserEvent::Image(data)).await?;
                    pending=true;
                }
            }
            frame=repair.next(&tab,&owner),if repair.pending() && frames.is_some() && !pending=>{
                if let Some(data)=frame {
                    let current=viewport(&tab);
                    if current!=size{post(current.clone()).await?;size=current;}
                    let slot=out.reserve().await?;
                    if repair.current(&tab,&owner) {
                        slot.send(BrowserEvent::Image(data));
                        pending=true;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) async fn desktop(host: &Shared, method: &str, input: &Value) -> Result<Value> {
    let tab = host
        .preview
        .lookup(required(input, "threadId")?, required(input, "tabId")?)?;
    match method {
        "desktop.browser.capture" => {
            let jpeg = tab.page()?.capture("jpeg", json!({"quality":85})).await?;
            Ok(json!({"image":jpeg}))
        }
        _ => bail!("Unknown browser request"),
    }
}

#[cfg(test)]
mod recovery_tests;
