use super::*;
use crate::terminal_tabs::{Cycle, Departure, LastClose, Tabs, cycle_shortcut};
use std::collections::VecDeque;
use vt100::{Cell, Parser};
use web_sys::HtmlElement;
mod composition;
#[path = "../../../../../common/ansi.rs"]
mod palette;
use std::rc::Rc;

#[derive(Properties, PartialEq)]
pub(super) struct Params {
    pub session: Session,
    pub thread: String,
    pub environment: String,
    pub preference: Option<String>,
    pub cwd: String,
    pub error: Callback<String>,
    pub closed_last: Callback<()>,
}
pub(super) struct Terminal {
    _metadata: Option<Subscription>,
    session: Option<Subscription>,
    tabs: Tabs,
    closing: LastClose,
    departure: Option<Departure>,
    listed: bool,
    attached: bool,
    active: String,
    parser: Parser,
    pid: Option<u64>,
    buffered: VecDeque<String>,
    writing: bool,
    focus: bool,
    input: NodeRef,
    canvas: NodeRef,
    _resize: EventListener,
    ime: Rc<composition::Composition>,
    composition_events: Option<[EventListener; 2]>,
}
pub(super) enum Msg {
    Meta(Reply),
    Attach(String, bool),
    Cycle(Cycle),
    Update(String, Reply),
    Close,
    Closed(u64, Reply),
    CloseExpired(u64),
    Clear,
    Key(String),
    Sent(String, Reply),
    Action(Reply),
    Resize,
    Focus,
    Scroll(i64),
}

fn key(e: KeyboardEvent, can_cycle: bool) -> Option<Msg> {
    if keyboard::reserved(&e) {
        return None;
    }
    let key = e.key();
    if matches!(key.as_str(), "[" | "]" | "{" | "}") {
        // AltGr can present as Ctrl+Alt while typing brackets. It must not
        // become navigation or a control byte sent to the shell.
        if e.get_modifier_state("AltGraph") {
            return None;
        }
        if let Some(direction) = cycle_shortcut(
            &window().navigator().platform().unwrap_or_default(),
            &key,
            &e.code(),
            e.ctrl_key(),
            e.alt_key(),
            e.meta_key(),
            e.shift_key(),
        ) {
            if !can_cycle || e.target() != document().active_element().map(Into::into) {
                return None;
            }
            e.prevent_default();
            e.stop_propagation();
            return (!e.repeat()).then_some(Msg::Cycle(direction));
        }
    }
    if e.meta_key() {
        return None;
    }
    let symbol = match key.as_str() {
        "Enter" => "\r",
        "Backspace" => "\x7f",
        "Escape" => "\x1b",
        "Tab" if e.shift_key() => "\x1b[Z",
        "Tab" => "\t",
        "ArrowUp" => "\x1b[A",
        "ArrowDown" => "\x1b[B",
        "ArrowLeft" => "\x1b[D",
        "ArrowRight" => "\x1b[C",
        "Home" => "\x1b[H",
        "End" => "\x1b[F",
        "Delete" => "\x1b[3~",
        "Insert" => "\x1b[2~",
        "PageUp" => "\x1b[5~",
        "PageDown" => "\x1b[6~",
        _ if e.ctrl_key() && key.len() == 1 => {
            let ch = key.as_bytes()[0].to_ascii_uppercase();
            if !(b'@'..=b'_').contains(&ch) {
                return None;
            }
            e.prevent_default();
            return Some(Msg::Key(((ch & 31) as char).to_string()));
        }
        _ => return None,
    };
    e.prevent_default();
    Some(Msg::Key(symbol.into()))
}
fn style(c: &Cell, cursor: bool) -> String {
    let mut fg = palette::rgb(c.fgcolor(), (219, 225, 239));
    let mut bg = palette::rgb(c.bgcolor(), (24, 27, 36));
    if c.inverse() != cursor {
        std::mem::swap(&mut fg, &mut bg);
    }
    let mut css = format!(
        "color:rgb({},{},{});background:rgb({},{},{});",
        fg.0, fg.1, fg.2, bg.0, bg.1, bg.2
    );
    if c.bold() {
        css.push_str("font-weight:bold;");
    }
    if c.italic() {
        css.push_str("font-style:italic;");
    }
    if c.underline() {
        css.push_str("text-decoration:underline;");
    }
    if c.dim() {
        css.push_str("opacity:.7;");
    }
    css
}
impl Terminal {
    fn remembered(&self, p: &Params) -> Option<String> {
        let key = p.preference.as_deref()?;
        let store = window().session_storage().ok()??;
        let raw = store.get_item(key).ok()??;
        let active = self.tabs.restore(&raw);
        if active.is_none() {
            let _ = store.remove_item(key);
        }
        active
    }

    fn remember(&self, p: &Params) {
        if let Some(key) = p.preference.as_deref()
            && let Some(value) = self.tabs.encode(&self.active)
            && let Ok(Some(store)) = window().session_storage()
        {
            let _ = store.set_item(key, &value);
        }
    }

    fn forget(&self, p: &Params) {
        if let Some(key) = p.preference.as_deref()
            && let Ok(Some(store)) = window().session_storage()
        {
            let _ = store.remove_item(key);
        }
    }

    fn detach(&mut self) {
        self.session = None;
        self.composition_events = None;
        self.ime = Rc::default();
        self.active.clear();
        self.attached = false;
        self.pid = None;
        self.focus = false;
        self.buffered.clear();
        self.writing = false;
        let (height, width) = self.size();
        self.parser = Parser::new(height, width, 2500);
    }

    fn attach(&mut self, ctx: &Context<Self>, key: String, restart: bool) {
        let p = ctx.props();
        self.closing.cancel();
        self.departure = None;
        self.active = key.clone();
        self.focus = true;
        let (height, width) = self.parser.screen().size();
        let data = json!({"threadId":p.thread,"terminalId":key,"rows":height,"cols":width,
            "cwd":p.cwd,"restartIfNotRunning":restart,"supportsSnapshotSequenceState":true});
        self.session = p.session.bus.subscribe(
            "terminal.attach",
            data,
            ctx.link().callback(move |v| Msg::Update(key.clone(), v)),
        );
    }

    fn size(&self) -> (u16, u16) {
        self.canvas.cast::<HtmlElement>().map_or((25, 70), |v| {
            let rows = ((v.client_height() - 22) / 18).clamp(4, 150) as u16;
            let cols = (((v.client_width() - 22) as f64 / 7.82) as i32).clamp(20, 280) as u16;
            (rows, cols)
        })
    }
    fn data(&self, ctx: &Context<Self>) -> Value {
        json!({"threadId":ctx.props().thread,"terminalId":self.active})
    }
    fn action(&self, ctx: &Context<Self>, method: &'static str, data: Value) {
        let api = ctx.props().session.bus.clone();
        ctx.link()
            .send_future(async move { Msg::Action(api.request(method, data).await) });
    }
    fn flush(&mut self, ctx: &Context<Self>) {
        if self.writing || self.pid.is_none() {
            return;
        }
        if let Some(text) = self.buffered.pop_front() {
            let mut data = self.data(ctx);
            let terminal = self.active.clone();
            data["expectedPid"] = json!(self.pid);
            data["data"] = json!(text);
            self.writing = true;
            let api = ctx.props().session.bus.clone();
            ctx.link().send_future(async move {
                Msg::Sent(terminal, api.request("terminal.write", data).await)
            });
        }
    }
    fn paint(&self) -> Html {
        let screen = self.parser.screen();
        let (height, width) = screen.size();
        let cursor = screen.cursor_position();
        let show = self.pid.is_some() && !screen.hide_cursor() && screen.scrollback() == 0;
        html! {for (0..height).map(|y|{
            let mut groups:Vec<(String,String)>=Vec::new();
            for x in 0..width{
                let Some(cell)=screen.cell(y,x)else{continue;};
                if cell.is_wide_continuation(){continue;}
                let css=style(cell,show&&cursor==(y,x));
                if groups.last().is_none_or(|v|v.0!=css){groups.push((css,String::new()));}
                groups.last_mut().unwrap().1.push_str(if cell.contents().is_empty(){" "}else{cell.contents()});
            }
            html!{<div class="vt-line">{for groups.into_iter().map(|(css,text)|html!{<span style={css}>{text}</span>})}</div>}
        })}
    }
}
impl Component for Terminal {
    type Message = Msg;
    type Properties = Params;
    fn create(ctx: &Context<Self>) -> Self {
        let cb = ctx.link().callback(|_| Msg::Resize);
        let resize = EventListener::new(&window(), "resize", move |_| cb.emit(()));
        let metadata = ctx.props().session.bus.subscribe(
            "subscribeTerminalMetadata",
            json!({}),
            ctx.link().callback(Msg::Meta),
        );
        Self {
            _metadata: metadata,
            session: None,
            tabs: Tabs::default(),
            closing: LastClose::default(),
            departure: None,
            listed: false,
            attached: false,
            active: String::new(),
            parser: Parser::new(25, 70, 2500),
            pid: None,
            buffered: VecDeque::new(),
            writing: false,
            focus: false,
            input: NodeRef::default(),
            canvas: NodeRef::default(),
            _resize: resize,
            ime: Rc::default(),
            composition_events: None,
        }
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        let p = ctx.props();
        match msg {
            Msg::Meta(Ok(value)) => {
                let Some(tabs) = Tabs::snapshot(&value, &p.environment, &p.thread) else {
                    return false;
                };
                if self.departure.as_ref().is_some_and(|d| d.stale(&tabs)) {
                    // While awaiting a post-close inventory, don't reattach
                    // the old ID or offer siblings that have also disappeared.
                    self.tabs.ids.retain(|id| tabs.has(id));
                    return true;
                }
                let hide = self.closing.observe(&tabs);
                if self.closing.pending() && self.active.is_empty() && !tabs.ids.is_empty() {
                    // A stale listing after the stream's closed event must not
                    // reattach the just-closed ID and implicitly start a shell.
                    return false;
                }
                let initial = !self.listed;
                let replaced = self.listed && self.tabs.manager != tabs.manager;
                let removed = self.tabs.has(&self.active) && !tabs.has(&self.active);
                let mut departure = self.departure.take();
                if removed {
                    departure = self.tabs.departure(&self.active);
                }
                let next = departure.and_then(|d| d.successor(&tabs));
                self.tabs = tabs;
                self.listed = true;
                if self.active.is_empty() || removed || replaced {
                    let remembered = self.remembered(p);
                    self.detach();
                    if let Some(id) = next
                        .or(remembered)
                        .or_else(|| self.tabs.ids.first().cloned())
                    {
                        self.attach(ctx, id, false);
                    } else if initial {
                        // Keep the existing first-open behavior for an explicitly
                        // empty inventory. A removal never creates another shell.
                        self.attach(ctx, "main".into(), false);
                    }
                } else if self.attached && self.tabs.has(&self.active) {
                    // A newly created tab's snapshot may predate its listing.
                    self.remember(p);
                }
                if hide {
                    p.closed_last.emit(());
                }
            }
            Msg::Cycle(direction) => {
                // Resolve against the latest visible list, never an ID captured
                // by a key handler before a tab disappeared.
                let Some(key) = self.tabs.adjacent(&self.active, direction) else {
                    return false;
                };
                self.detach();
                self.attach(ctx, key, false);
            }
            Msg::Attach(key, restart) => {
                if !restart && !self.tabs.has(&key) {
                    return false;
                }
                self.detach();
                self.attach(ctx, key, restart);
            }
            Msg::Update(key, _) | Msg::Sent(key, _) if key != self.active => return false,
            Msg::Update(_, Ok(event)) => match s(&event, "type") {
                "snapshot" => {
                    let snap = &event["snapshot"];
                    self.attached = true;
                    self.remember(p);
                    self.pid = snap["pid"].as_u64();
                    self.parser = Parser::new(
                        snap["rows"].as_u64().unwrap_or(25).clamp(1, 500) as u16,
                        snap["cols"].as_u64().unwrap_or(70).clamp(1, 1000) as u16,
                        2500,
                    );
                    self.parser.process(s(snap, "history").as_bytes());
                    ctx.link().send_message(Msg::Resize);
                }
                "output" => self.parser.process(s(&event, "data").as_bytes()),
                "closed" => {
                    self.departure = self.tabs.departure(&self.active);
                    self.tabs.ids.retain(|id| id != &self.active);
                    self.forget(p);
                    self.detach();
                }
                "exited" => {
                    // Exited is not removed. Its history remains selectable.
                    self.closing.cancel();
                    self.pid = None;
                    self.buffered.clear();
                }
                "cleared" => {
                    let (h, w) = self.size();
                    self.parser = Parser::new(h, w, 2500);
                }
                _ => return false,
            },
            Msg::Key(data) if self.pid.is_some() => {
                self.parser.screen_mut().set_scrollback(0);
                if data.encode_utf16().count() > 65_536 || self.buffered.len() >= 1024 {
                    p.error.emit("터미널에 보낼 입력이 너무 큽니다.".into());
                    return false;
                }
                self.buffered.push_back(data);
                self.flush(ctx);
                return false;
            }
            Msg::Key(_) => return false,
            Msg::Sent(_, result) => {
                self.writing = false;
                if let Err(e) = result {
                    self.buffered.clear();
                    p.error.emit(e);
                } else {
                    self.flush(ctx);
                }
                return false;
            }
            Msg::Scroll(delta) => {
                let n = (self.parser.screen().scrollback() as i64 + delta).max(0) as usize;
                self.parser.screen_mut().set_scrollback(n);
            }
            Msg::Resize => {
                let size = self.size();
                if self.parser.screen().size() != size && self.pid.is_some() {
                    self.parser.screen_mut().set_size(size.0, size.1);
                    let mut data = self.data(ctx);
                    data["rows"] = json!(size.0);
                    data["cols"] = json!(size.1);
                    self.action(ctx, "terminal.resize", data);
                }
            }
            Msg::Close => {
                if self.closing.pending()
                    || self.active.is_empty()
                    || self.pid.is_none()
                    || !p.session.permits("terminal:operate")
                    || !window()
                        .confirm_with_message("이 터미널의 프로세스를 종료할까요?")
                        .unwrap_or(false)
                {
                    return false;
                }
                let data = self.data(ctx);
                if let Some(token) = self.closing.start(&self.tabs, &self.active) {
                    let api = p.session.bus.clone();
                    ctx.link().send_future(async move {
                        Msg::Closed(token, api.request("terminal.close", data).await)
                    });
                } else {
                    self.action(ctx, "terminal.close", data);
                }
            }
            Msg::Closed(token, result) => {
                if !self.closing.current(token) {
                    return false;
                }
                if let Err(reason) = result {
                    self.closing.cancel();
                    p.error.emit(reason);
                } else if self.closing.acknowledge(token) {
                    p.closed_last.emit(());
                } else {
                    // A lost inventory must not leave the button disabled or
                    // allow an unrelated, much later removal to hide a panel.
                    ctx.link().send_future(async move {
                        gloo_timers::future::TimeoutFuture::new(10_000).await;
                        Msg::CloseExpired(token)
                    });
                }
            }
            Msg::CloseExpired(token) => {
                if !self.closing.current(token) {
                    return false;
                }
                self.closing.cancel();
            }
            Msg::Focus => self.focus = true,
            Msg::Clear => self.action(ctx, "terminal.clear", self.data(ctx)),
            Msg::Meta(Err(e)) | Msg::Update(_, Err(e)) | Msg::Action(Err(e)) => p.error.emit(e),
            Msg::Action(Ok(_)) => return false,
        }
        true
    }
    fn rendered(&mut self, ctx: &Context<Self>, _: bool) {
        if let Some(field) = self.input.cast::<HtmlTextAreaElement>() {
            if self.composition_events.is_none() {
                field.set_value("");
                self.composition_events =
                    Some(self.ime.attach(&field, ctx.link().callback(Msg::Key)));
            }
            if std::mem::take(&mut self.focus) {
                let _ = field.focus();
            }
        }
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let ime = self.ime.clone();
        let input = link.batch_callback(move |event: InputEvent| ime.input(event).map(Msg::Key));
        let ime = self.ime.clone();
        let can_cycle = self.tabs.ids.len() > 1 && self.tabs.has(&self.active);
        let onkeydown = link.batch_callback(move |event: KeyboardEvent| {
            if ime.active() {
                event.stop_propagation();
                return None;
            }
            key(event, can_cycle)
        });
        let bracketed = self.parser.screen().bracketed_paste();
        let paste = link.batch_callback(move |e: Event| {
            let text = e
                .dyn_ref::<web_sys::ClipboardEvent>()?
                .clipboard_data()?
                .get_data("text/plain")
                .ok()?;
            e.prevent_default();
            let text = text.replace('\x1b', "");
            if !bracketed
                && text.contains(['\n', '\r'])
                && !window()
                    .confirm_with_message(
                        "여러 줄을 터미널에 붙여넣을까요? 명령이 실행될 수 있습니다.",
                    )
                    .unwrap_or(false)
            {
                return None;
            }
            Some(Msg::Key(if bracketed {
                format!("\x1b[200~{text}\x1b[201~")
            } else {
                text
            }))
        });
        let restart = self.active.clone();
        html! {<div class="terminal">
            <div class="bar tabs">
                <select aria-label="터미널 선택" onchange={link.callback(|e|Msg::Attach(select(e),false))}>
                    {for self.tabs.ids.iter().enumerate().map(|(i,t)|html!{<option value={t.clone()} selected={*t==self.active}>{format!("셸 {}",i+1)}</option>})}
                </select>
                <button class="subtle" onclick={link.callback(|_|Msg::Attach(id(),true))}>{"+ 새 셸"}</button>
                if self.pid.is_some(){
                    <button class="subtle" onclick={link.callback(|_|Msg::Clear)}>{"비우기"}</button>
                    <button class="subtle" disabled={self.closing.pending()} onclick={link.callback(|_|Msg::Close)}>{"종료"}</button>
                }else if !self.active.is_empty(){
                    <button onclick={link.callback(move|_|Msg::Attach(restart.clone(),true))}>{"재시작"}</button>
                }
            </div>
            <div class="vt" ref={self.canvas.clone()} onclick={link.callback(|_|Msg::Focus)}
                onwheel={link.callback(|e:WheelEvent|Msg::Scroll(if e.delta_y()>0.{-4}else{4}))}>
                <textarea key={self.active.clone()} ref={self.input.clone()} class="vt-input" aria-label="터미널 입력" spellcheck="false" autocapitalize="off"
                    {onkeydown} oninput={input} onpaste={paste}/>
                {self.paint()}
            </div>
            <div class="bar tabs">
                {for [("Ctrl+C","\x03"),("Ctrl+D","\x04"),("Esc","\x1b"),("Tab","\t"),("↑","\x1b[A"),("↓","\x1b[B")]
                    .into_iter().map(|(label,key)|html!{<button class="subtle" onclick={link.callback(move|_|Msg::Key(key.into()))}>{label}</button>})}
            </div>
        </div>}
    }
}
