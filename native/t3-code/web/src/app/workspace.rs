use super::*;
use gloo_timers::callback::Timeout;
use rpc::{Bus, Reply, Subscription};
mod answer;
mod chat;
mod files;
mod home;
mod picker;
mod prompt;
mod queue;
mod scope;
mod stash;
mod tools;
pub(super) fn init_theme() {
    tools::apply_theme(&tools::theme());
}

fn permitted(auth: &Value, scope: &str) -> bool {
    rows(auth, "permissions").iter().any(|v| v == scope)
}
fn date(ms: f64) -> String {
    js_sys::Date::new(&JsValue::from_f64(js_sys::Date::now() + ms))
        .to_iso_string()
        .into()
}
fn record<'a>(data: &'a Value, name: &str, key: &str) -> &'a Value {
    rows(data, name)
        .iter()
        .find(|v| v["id"] == key)
        .unwrap_or(&Value::Null)
}
fn select(e: Event) -> String {
    e.target_unchecked_into::<web_sys::HtmlSelectElement>()
        .value()
}

#[derive(Properties, PartialEq, Clone)]
struct Session {
    bus: Bus,
    auth: Value,
}
impl Session {
    fn permits(&self, scope: &str) -> bool {
        permitted(&self.auth, scope)
    }
    fn operate(&self) -> bool {
        self.permits("orchestration:operate")
    }
}

pub(super) struct Page {
    credential: String,
    auth: Value,
    bus: Option<Bus>,
    online: bool,
    retry: Option<Timeout>,
    attempts: u8,
    busy: bool,
    message: String,
}
pub(super) enum Msg {
    Edit(String),
    Login,
    Session(Reply),
    Ticket(Reply),
    Connected(bool),
    Retry,
}
impl Page {
    fn reconnect(&mut self, ctx: &Context<Self>) {
        self.busy = false;
        self.online = false;
        if self.retry.is_some() {
            return;
        }
        let callback = ctx.link().callback(|_| Msg::Retry);
        let delay = 500u32 << self.attempts.min(5);
        self.retry = Some(Timeout::new(delay, move || callback.emit(())));
        self.attempts = self.attempts.saturating_add(1);
    }
    fn login(&mut self, ctx: &Context<Self>) {
        self.busy = true;
        self.message.clear();
        let raw = std::mem::take(&mut self.credential);
        let token = raw
            .trim()
            .rsplit_once("#token=")
            .map_or(raw.trim(), |v| v.1)
            .to_owned();
        ctx.link().send_future(async move {
            let session = async move {
                if !token.is_empty() {
                    post("/api/auth/browser-session", json!({"credential":token})).await?;
                }
                get("/api/auth/session").await
            };
            Msg::Session(session.await)
        });
    }
}
impl Component for Page {
    type Message = Msg;
    type Properties = ();
    fn create(ctx: &Context<Self>) -> Self {
        let location = window().location();
        let hash = location.hash().unwrap_or_default();
        let credential = url::form_urlencoded::parse(hash.trim_start_matches('#').as_bytes())
            .find_map(|(key, value)| (key == "token").then(|| value.into_owned()))
            .unwrap_or_default();
        if !credential.is_empty() {
            replace("/");
        }
        let mut view = Self {
            credential,
            auth: Value::Null,
            bus: None,
            online: false,
            retry: None,
            attempts: 0,
            busy: false,
            message: String::new(),
        };
        view.login(ctx);
        view
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Login if !self.busy => self.login(ctx),
            Msg::Login => return false,
            Msg::Edit(value) => self.credential = value,
            Msg::Session(reply) => {
                self.busy = false;
                match reply {
                    Ok(data) if data["authenticated"] == true => {
                        if !permitted(&data, "orchestration:read") {
                            self.message = "이 세션에는 대화 읽기 권한이 없습니다.".into();
                            self.auth = Value::Null;
                            self.bus = None;
                        } else {
                            self.auth = data;
                            ctx.link().send_future(async {
                                Msg::Ticket(post("/api/auth/websocket-ticket/rpc", json!({})).await)
                            });
                        }
                    }
                    Ok(data) => {
                        self.auth = data;
                        self.bus = None;
                        self.online = false;
                    }
                    Err(message) if self.auth["authenticated"] == true => {
                        self.message = message;
                        self.reconnect(ctx);
                    }
                    Err(message) => self.message = message,
                }
            }
            Msg::Ticket(reply) => {
                let status = ctx.link().callback(Msg::Connected);
                match reply.and_then(|v| Bus::new(s(&v, "ticket"), status)) {
                    Ok(bus) => self.bus = Some(bus),
                    Err(e) => {
                        self.message = e;
                        self.reconnect(ctx);
                    }
                }
            }
            Msg::Connected(true) => {
                self.online = true;
                self.attempts = 0;
                self.retry = None;
                self.message.clear();
            }
            Msg::Connected(false) => self.reconnect(ctx),
            Msg::Retry => {
                self.retry = None;
                if !self.online {
                    self.login(ctx);
                }
            }
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        if self.auth["authenticated"] == true {
            if let Some(bus) = self.bus.as_ref().filter(|_| self.online) {
                let session = Session {
                    bus: bus.clone(),
                    auth: self.auth.clone(),
                };
                return html! {<ContextProvider<Bus> context={bus.clone()}><scope::Boundary ..session /></ContextProvider<Bus>>};
            }
            return html! {<div class="loading">{logo()}{busy()}
                if self.attempts>0{<span>{"서버에 다시 연결하는 중…"}</span>}
                {alert(&self.message)}
            </div>};
        }
        let onsubmit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            Msg::Login
        });
        html! {<section class="gate"><div class="sheet">
            {logo()}<h1>{"컴퓨터에 연결"}</h1>
            <p>{"Code · Rust의 연결 설정에서 이 기기에 사용할 일회용 코드를 만드세요."}</p>
            <form {onsubmit}>
                <label for="pair-token">{"연결 코드"}</label>
                <input id="pair-token" type="password" autocomplete="one-time-code" placeholder="연결 코드 또는 링크"
                    value={self.credential.clone()} disabled={self.busy} oninput={ctx.link().callback(|v|Msg::Edit(field(v)))}/>
                <button type="submit" class="primary full" disabled={self.busy||self.credential.trim().is_empty()}>{"연결"}</button>
            </form>
            {alert(&self.message)}
        </div></section>}
    }
}
