use super::*;
use web_sys::{File, FormData};

#[derive(PartialEq)]
enum Phase {
    Checking,
    Join,
    Active,
    Ended,
}
pub(super) struct Page {
    phase: Phase,
    invite: Invitation,
    stream: Option<Stream>,
    connected: bool,
    current: Value,
    timeline: Timeline,
    message: String,
    busy: bool,
    name: String,
    text: String,
    files: Vec<File>,
    input: NodeRef,
    viewport: NodeRef,
    follow: bool,
    scroll: Option<i32>,
    history: bool,
    mobile: bool,
}
pub(super) enum Msg {
    Session(bool),
    EditName(String),
    Join,
    Joined(Result<Value, String>),
    Data(Value),
    Online(bool),
    Earlier,
    History(String, Result<Value, String>),
    Edit(String),
    File,
    Remove(usize),
    Propose,
    Sent(Result<Value, String>),
    Toggle,
    Follow,
}
impl Page {
    fn check(&self, ctx: &Context<Self>) {
        let url = self.invite.url("session");
        ctx.link().send_future(async move {
            let valid = match Request::get(&url).send().await {
                Ok(r) if r.status() == 401 || r.status() == 403 => false,
                Ok(r) if r.ok() => true,
                _ => return Msg::Online(false),
            };
            Msg::Session(valid)
        });
    }
    fn open(&mut self, ctx: &Context<Self>) {
        self.phase = Phase::Active;
        self.message.clear();
        self.invite.token.clear();
        replace(&query("/guest", &[("share", &self.invite.key)]));
        let link = ctx.link();
        match Stream::new(
            &self.invite.url("stream"),
            link.callback(Msg::Data),
            link.callback(Msg::Online),
        ) {
            Ok(stream) => self.stream = Some(stream),
            Err(err) => self.message = err,
        }
    }
    fn close(&mut self) {
        self.stream = None;
        self.phase = Phase::Ended;
        self.current = Value::Null;
        self.timeline = Timeline::default();
        self.files.clear();
        self.text.clear();
        self.message.clear();
    }
    fn files(&mut self) {
        let Some(input) = self.input.cast::<HtmlInputElement>() else {
            return;
        };
        let Some(files) = input.files() else {
            return;
        };
        let mut next = self.files.clone();
        for i in 0..files.length() {
            if let Some(f) = files.item(i) {
                next.push(f);
            }
        }
        input.set_value("");
        self.message.clear();
        if next.len() > 4 {
            self.message = "파일은 4개까지 첨부할 수 있습니다.".into();
        } else if next.iter().any(|file| file.size() == 0.) {
            self.message = "빈 파일은 첨부할 수 없습니다.".into();
        } else if next.iter().map(|file| file.size()).sum::<f64>() > 10. * 1024. * 1024. {
            self.message = "첨부 용량을 10 MB 이내로 줄여 주세요.".into();
        } else {
            self.files = next;
        }
    }
    fn body(&self) -> Result<FormData, String> {
        let form = FormData::new().map_err(network)?;
        form.append_with_str("text", self.text.trim())
            .map_err(network)?;
        form.append_with_str("shareId", &self.invite.key)
            .map_err(network)?;
        for file in &self.files {
            form.append_with_blob_and_filename("file", file, &file.name())
                .map_err(network)?;
        }
        Ok(form)
    }
    fn can_propose(&self) -> bool {
        self.phase == Phase::Active
            && !self.busy
            && self.connected
            && rows(&self.current, "messages")
                .iter()
                .filter(|msg| msg["status"] == "pending")
                .count()
                < 3
    }
    fn proposal(&self, ctx: &Context<Self>, m: &Value) -> Html {
        let state = match s(m, "status") {
            "sent" => "전송됨",
            "dismissed" => "거절됨",
            _ => "검토 대기",
        };
        let open = ctx.link().callback(|_| Msg::Toggle);
        html! {<article class="proposal" key={s(m,"id").to_owned()}>
            <div class="byline"><span class={classes!("tag",s(m,"status").to_owned())}>{state}</span>
                <time>{time(s(m,"submittedAt"))}</time></div>
            <p class="prompt">{s(m,"text")}</p>
            if m["status"]!="dismissed"{
                <div class="attachments">{for rows(m,"attachments").iter().map(|a|thread::attachment(a,&self.invite.key))}</div>
            }
            if self.mobile{<button class="subtle" onclick={open}>{"대화 보기"}</button>}
        </article>}
    }
    fn join(&self, ctx: &Context<Self>) -> Html {
        let onsubmit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            Msg::Join
        });
        html! {<section class="gate">
            <div class="sheet">
                {logo()}
                if self.phase==Phase::Checking{
                    <h1>{"초대 확인 중"}</h1>{busy()}
                }else if self.phase==Phase::Ended{
                    <h1>{"공유가 종료되었습니다"}</h1>
                    <p>{"다시 참여하려면 대화 소유자에게 새 초대 링크를 요청하세요."}</p>
                }else{
                    <h1>{"공유 대화에 참여"}</h1>
                    <p>{"이전 대화와 새 답변을 보고 메시지를 제안할 수 있습니다. 소유자가 승인한 메시지만 모델에 전달됩니다."}</p>
                    <form {onsubmit}>
                        <label for="guest-name">{"표시할 이름"}</label>
                        <input id="guest-name" maxlength="40" autocomplete="nickname" placeholder="이름 입력"
                            value={self.name.clone()} oninput={ctx.link().callback(|e|Msg::EditName(field(e)))} disabled={self.busy}/>
                        <button type="submit" class="primary full" disabled={self.busy||self.name.trim().is_empty()}>{"참여하기"}</button>
                    </form>
                    <small>{"한 사람만 사용할 수 있는 링크입니다. 다시 열 때는 같은 브라우저를 사용하세요."}</small>
                }
                {alert(&self.message)}
            </div>
        </section>}
    }
}
impl Component for Page {
    type Message = Msg;
    type Properties = ();
    fn create(ctx: &Context<Self>) -> Self {
        let location = window().location();
        let invite = Invitation::parse(
            &location.hash().unwrap_or_default(),
            &location.search().unwrap_or_default(),
        );
        let mut page = Self {
            phase: Phase::Checking,
            invite,
            stream: None,
            connected: false,
            current: Value::Null,
            timeline: Timeline::default(),
            message: String::new(),
            busy: false,
            name: String::new(),
            text: String::new(),
            files: vec![],
            input: NodeRef::default(),
            viewport: NodeRef::default(),
            follow: true,
            scroll: None,
            history: false,
            mobile: false,
        };
        if page.invite.key.is_empty() {
            page.close();
        } else {
            page.check(ctx);
        }
        page
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        if self.phase == Phase::Ended {
            return false;
        }
        match msg {
            Msg::Session(true) => {
                if self.stream.is_none() {
                    self.open(ctx);
                }
            }
            Msg::Session(false) => {
                if self.invite.token.is_empty() {
                    self.close();
                } else {
                    self.phase = Phase::Join;
                }
            }
            Msg::EditName(name) => self.name = name,
            Msg::Join if !self.busy && !self.name.trim().is_empty() => {
                self.busy = true;
                self.message.clear();
                let payload = json!({"credential":self.invite.token,"name":self.name.trim()});
                ctx.link().send_future(async move {
                    Msg::Joined(post("/api/guest/redeem", payload).await)
                });
            }
            Msg::Joined(result) => {
                self.busy = false;
                match result {
                    Ok(_) => self.open(ctx),
                    Err(e) => self.message = e,
                }
            }
            Msg::Data(value) => {
                self.connected = true;
                match s(&value, "type") {
                    "view" => {
                        self.current = value["view"].clone();
                        document()
                            .set_title(&format!("{} · Code · Rust", s(&self.current, "title")));
                    }
                    "thread" => self.timeline.snapshot(&value["item"]),
                    "ended" => self.close(),
                    _ => return false,
                }
            }
            Msg::Online(connected) => {
                self.connected = connected;
                if !connected {
                    let url = self.invite.url("session");
                    ctx.link().send_future(async move {
                        gloo_timers::future::TimeoutFuture::new(2000).await;
                        match Request::get(&url).send().await {
                            Ok(r) if r.status() == 403 || r.status() == 401 => Msg::Session(false),
                            Ok(r) if r.ok() => Msg::Session(true),
                            _ => Msg::Online(false),
                        }
                    });
                }
            }
            Msg::Edit(text) => self.text = text,
            Msg::File => self.files(),
            Msg::Remove(n) if n < self.files.len() => {
                self.files.remove(n);
            }
            Msg::Propose
                if self.can_propose()
                    && (!self.files.is_empty() || !self.text.trim().is_empty()) =>
            {
                let form = match self.body() {
                    Ok(data) => data,
                    Err(e) => {
                        self.message = e;
                        return true;
                    }
                };
                self.busy = true;
                self.message.clear();
                let url = self.invite.url("messages");
                ctx.link().send_future(async move {
                    let send = async move {
                        let response = Request::post(&url)
                            .body(form)
                            .map_err(network)?
                            .send()
                            .await
                            .map_err(network)?;
                        decode(response).await
                    };
                    Msg::Sent(send.await)
                });
            }
            Msg::Sent(result) => {
                self.busy = false;
                match result {
                    Ok(_) => {
                        self.files.clear();
                        self.text.clear();
                        self.message.clear();
                        self.mobile = true;
                    }
                    Err(err) => self.message = err,
                }
            }
            Msg::Toggle => self.mobile = !self.mobile,
            Msg::Earlier if !self.history => {
                let Some(cursor) = self.timeline.cursor.clone() else {
                    return false;
                };
                let url = share_path("history", &self.invite.key, Some(("cursor", &cursor)));
                self.history = true;
                ctx.link()
                    .send_future(async move { Msg::History(cursor, get(&url).await) });
            }
            Msg::History(cursor, result) => {
                self.history = false;
                self.follow = false;
                self.scroll = self
                    .viewport
                    .cast::<web_sys::HtmlElement>()
                    .map(|v| v.scroll_height() - v.scroll_top());
                match result {
                    Ok(page) => self.timeline.prepend(&cursor, page),
                    Err(e) => self.message = e,
                }
            }
            Msg::Follow => {
                if let Some(v) = self.viewport.cast::<web_sys::HtmlElement>() {
                    self.follow = v.scroll_height() - v.scroll_top() - v.client_height() < 64;
                }
                return false;
            }
            _ => return false,
        }
        true
    }
    fn rendered(&mut self, _: &Context<Self>, _: bool) {
        if let Some(v) = self.viewport.cast::<web_sys::HtmlElement>() {
            if let Some(anchor) = self.scroll.take() {
                v.set_scroll_top(v.scroll_height() - anchor);
            } else if self.follow {
                v.set_scroll_top(v.scroll_height());
            }
        }
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        if self.phase != Phase::Active {
            return self.join(ctx);
        }
        let view = &self.current;
        let key = &self.invite.key;
        let messages = rows(view, "messages");
        let pending = messages.iter().filter(|v| v["status"] == "pending").count();
        let disabled = !self.can_propose();
        let submit = ctx.link().callback(|e: SubmitEvent| {
            e.prevent_default();
            Msg::Propose
        });
        let keydown = ctx.link().batch_callback(move |e: KeyboardEvent| {
            (!disabled && keyboard::send(&e, false)).then_some(Msg::Propose)
        });
        html! {<div class={classes!("guest",self.mobile.then_some("show-proposals"))}>
            <header>{logo()}<span class="separator"></span>
                <div class="cut title">{s(view,"title")}</div>
                <span class={classes!("status",self.connected.then_some("live"))}>{if self.connected{"공유 중"}else{"재연결 중"}}</span>
                <button class="mobile-only" onclick={ctx.link().callback(|_|Msg::Toggle)}>{if self.mobile{"대화 보기".into()}else{format!("내 제안 {pending}")}}</button>
            </header>
            <div class="conversation">
                <div class="timeline" ref={self.viewport.clone()} onscroll={ctx.link().callback(|_|Msg::Follow)}>
                    <div class="column">
                        if self.timeline.cursor.is_some(){
                            <button class="subtle earlier" disabled={self.history} onclick={ctx.link().callback(|_|Msg::Earlier)}>{"이전 대화 불러오기"}</button>
                        }
                        {for self.timeline.items().map(|item|html!{<thread::Row key={s(item,"id").to_owned()} data={item.clone()} share={key.clone()} status={rows(&self.timeline.current,"runs").iter().find(|r|r["id"]==item["runId"]).map(|r|s(r,"status").to_string()).unwrap_or_default()}/>})}
                        if self.timeline.current.is_null(){ {busy()} }
                    </div>
                </div>
                <div class="compose-wrap">
                    <form class="compose column" onsubmit={submit}>
                        <textarea placeholder="소유자에게 메시지 제안…" aria-label="메시지 제안" maxlength="4000"
                          value={self.text.clone()} oninput={ctx.link().callback(|e|Msg::Edit(textarea(e)))} disabled={self.busy} onkeydown={keydown}/>
                        if !self.files.is_empty(){
                            <div class="attachments">{for self.files.iter().enumerate().map(|(n,f)|html!{
                                <button type="button" class="file" disabled={self.busy} onclick={ctx.link().callback(move|_|Msg::Remove(n))}>{format!("{}  ×",f.name())}</button>
                            })}</div>
                        }
                        {alert(&self.message)}
                        <div class="bar">
                            <label class="button" for="files">{"+ 파일"}</label>
                            <input class="hidden" type="file" multiple=true id="files" ref={self.input.clone()}
                                onchange={ctx.link().callback(|_|Msg::File)} disabled={disabled}/>
                            <small class="cut">{if pending>=3{"소유자 검토 대기 중"}else{s(&view["model"],"name")}}</small>
                            <button type="submit" class="primary" disabled={disabled||(self.text.trim().is_empty()&&self.files.is_empty())}>{"제안 보내기"}</button>
                        </div>
                    </form>
                    <small>{"소유자가 승인한 제안만 전송됩니다."}</small>
                </div>
            </div>
            <aside class="proposals">
                <div class="byline"><h2>{"내 제안"}</h2><span class="tag">{format!("{pending} / 3")}</span></div>
                <div class="identity">{s(view,"guestName")}<small>{format!("{} 만료",time(s(view,"expiresAt")))}</small></div>
                if messages.is_empty(){
                    <p class="empty">{"보낸 제안과 소유자의 검토 결과가 여기에 표시됩니다."}</p>
                }
                {for messages.iter().rev().map(|m|self.proposal(ctx,m))}
            </aside>
        </div>}
    }
}
