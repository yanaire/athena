//! One multiplexed v2 connection per window. Losing the connection
//! cancels pending writes. Only subscriptions are recreated by the UI.
use super::*;
use futures_channel::oneshot;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};
use web_sys::WebSocket;

pub(super) type Reply = Result<Value, String>;
type Receiver = Callback<Reply>;
struct Pending {
    stream: bool,
    callback: Receiver,
}

struct Inner {
    ws: WebSocket,
    next: Cell<u32>,
    pending: RefCell<HashMap<u32, Pending>>,
    listeners: RefCell<Vec<EventListener>>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.listeners.get_mut().clear();
        let _ = self.ws.close();
    }
}
#[derive(Clone)]
pub(super) struct Bus(Rc<Inner>);
impl PartialEq for Bus {
    fn eq(&self, rhs: &Self) -> bool {
        Rc::ptr_eq(&self.0, &rhs.0)
    }
}
pub(super) struct Subscription {
    owner: Weak<Inner>,
    key: u32,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(inner) = self.owner.upgrade()
            && inner.pending.borrow_mut().remove(&self.key).is_some()
        {
            let _ = inner.send(json!({"_tag":"Interrupt","requestId":self.key,"interruptors":[]}));
        }
    }
}
fn rpc_failure(exit: &Value) -> String {
    let cause = &exit["cause"][0]["error"];
    if let Some(msg) = cause["message"]
        .as_str()
        .or_else(|| cause["reason"].as_str())
    {
        return msg.into();
    }
    cause["_tag"]
        .as_str()
        .unwrap_or("요청을 처리하지 못했습니다.")
        .into()
}
impl Inner {
    fn send(&self, value: Value) -> Result<(), String> {
        if self.ws.ready_state() != WebSocket::OPEN {
            return Err("서버와 연결되지 않았습니다.".into());
        }
        self.ws.send_with_str(&value.to_string()).map_err(network)
    }
    fn receive(&self, text: &str) {
        let Ok(packet) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let Some(key) = packet["requestId"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
        else {
            return;
        };
        match s(&packet, "_tag") {
            "Chunk" => {
                let call = self
                    .pending
                    .borrow()
                    .get(&key)
                    .map(|c| (c.callback.clone(), c.stream));
                if let Some((cb, stream)) = call {
                    for item in rows(&packet, "values") {
                        if item["kind"] != "synchronized" {
                            cb.emit(Ok(item.clone()));
                        }
                        if !stream {
                            break;
                        }
                    }
                    let _ = self.send(json!({"_tag":"Ack","requestId":key}));
                }
            }
            "Exit" => {
                let call = self.pending.borrow_mut().remove(&key);
                if let Some(call) = call {
                    let exit = &packet["exit"];
                    if exit["_tag"] == "Success" {
                        if !call.stream {
                            call.callback.emit(Ok(exit["value"].clone()));
                        }
                    } else {
                        call.callback.emit(Err(rpc_failure(exit)));
                    }
                }
            }
            _ => {}
        }
    }
}
impl Bus {
    pub fn new(ticket: &str, status: Callback<bool>) -> Result<Self, String> {
        let location = window().location();
        let protocol = if location.protocol().map_err(network)? == "https:" {
            "wss"
        } else {
            "ws"
        };
        let url = format!(
            "{protocol}://{}{}",
            location.host().map_err(network)?,
            query(
                "/ws",
                &[("orchestrationProtocol", "2"), ("wsTicket", ticket)]
            )
        );
        let ws = WebSocket::new(&url).map_err(network)?;
        let inner = Rc::new(Inner {
            ws,
            next: Cell::new(1),
            pending: Default::default(),
            listeners: Default::default(),
        });
        let active = status.clone();
        let frames = Rc::downgrade(&inner);
        let closing = Rc::downgrade(&inner);
        let socket = &inner.ws;
        *inner.listeners.borrow_mut() = vec![
            EventListener::new(socket, "open", move |_| active.emit(true)),
            EventListener::new(socket, "message", move |event| {
                if let Some(text) = event
                    .dyn_ref::<MessageEvent>()
                    .and_then(|m| m.data().as_string())
                    && let Some(owner) = frames.upgrade()
                {
                    owner.receive(&text);
                }
            }),
            EventListener::new(socket, "close", move |_| {
                if let Some(owner) = closing.upgrade() {
                    let pending = owner.pending.take();
                    for (_, request) in pending {
                        if !request.stream {
                            request.callback.emit(Err(
                                "서버 연결이 끊겼습니다. 처리 상태를 다시 확인하세요.".into(),
                            ));
                        }
                    }
                }
                status.emit(false);
            }),
        ];
        Ok(Self(inner))
    }
    fn start(
        &self,
        method: &str,
        data: Value,
        stream: bool,
        receiver: Receiver,
    ) -> Result<Subscription, String> {
        let key = self.0.next.get();
        self.0.next.set(key.wrapping_add(1));
        self.0
            .send(json!({"_tag":"Request","id":key,"tag":method,"payload":data,"headers":[]}))?;
        self.0.pending.borrow_mut().insert(
            key,
            Pending {
                stream,
                callback: receiver,
            },
        );
        Ok(Subscription {
            owner: Rc::downgrade(&self.0),
            key,
        })
    }
    pub fn subscribe(&self, method: &str, data: Value, cb: Receiver) -> Option<Subscription> {
        match self.start(method, data, true, cb.clone()) {
            Ok(handle) => Some(handle),
            Err(msg) => {
                cb.emit(Err(msg));
                None
            }
        }
    }
    pub async fn request(&self, method: &str, data: Value) -> Reply {
        let (tx, rx) = oneshot::channel();
        let sender = RefCell::new(Some(tx));
        let _call = self.start(
            method,
            data,
            false,
            Callback::from(move |data| {
                if let Some(tx) = sender.take() {
                    let _ = tx.send(data);
                }
            }),
        )?;
        futures_util::select! {
            result=futures_util::FutureExt::fuse(rx)=>result.map_err(network)?,
            _=futures_util::FutureExt::fuse(gloo_timers::future::TimeoutFuture::new(300_000))=>Err("요청 시간이 초과되었습니다.".into())
        }
    }
    pub async fn command(&self, thread: &str, mut data: Value) -> Reply {
        data["threadId"] = json!(thread);
        data["commandId"] = json!(id());
        self.request("orchestration.dispatchCommand", data).await
    }
}
