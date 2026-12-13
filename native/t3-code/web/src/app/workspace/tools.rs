use super::*;
use crate::managed_ui::Policy;
use crate::shortcut::SendShortcut;

#[derive(Properties, PartialEq)]
pub(super) struct Props {
    pub session: Session,
    pub config: Value,
    pub close: Callback<()>,
    pub send_shortcut: SendShortcut,
    pub on_shortcut: Callback<SendShortcut>,
}
pub(super) struct Settings {
    tab: usize,
    pending: bool,
    error: String,
    theme: String,
    clients: Value,
    _feed: Option<Subscription>,
}
pub(super) enum Msg {
    Tab(usize),
    Theme(String),
    Set(&'static str, Value),
    Result(Reply),
    Refresh,
    Access(Reply),
    Logout,
    Leave(Reply),
    Revoke(String),
}
pub fn apply_theme(theme: &str) {
    if let Some(doc) = document().document_element() {
        let _ = doc.set_attribute("data-theme", theme);
    }
}
pub fn theme() -> String {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item("t3-theme").ok().flatten())
        .unwrap_or_else(|| "system".into())
}
impl Settings {
    fn general(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let p = ctx.props();
        let prefs = &p.config["settings"];
        let policy = Policy::from_config(&p.config);
        let mode_lock = policy.setting("defaultRuntimeMode");
        let mode_hint = mode_lock.clone().or_else(|| policy.ceiling());
        let edit = !p.config.is_null() && !self.pending && p.session.permits("settings:write");
        html! {<>
            <h2>{"일반"}</h2>
            <div class="option-line"><label for="theme">{"이 브라우저의 테마"}</label>
                <select id="theme" onchange={link.callback(|e|Msg::Theme(select(e)))}>
                    {for [("system","시스템"),("light","밝게"),("dark","어둡게")].into_iter().map(|(key,label)|
                        html!{<option value={key} selected={self.theme==key}>{label}</option>})}
                </select>
            </div>
            <label class="option-line">{"전송 단축키"}
                <select aria-label="전송 단축키" onchange={p.on_shortcut.reform(|e|SendShortcut::parse(&select(e)))}>
                    {for [(SendShortcut::Enter,"Enter"),(SendShortcut::Multiline,"여러 줄은 ⌘ / Ctrl + Enter"),(SendShortcut::Modified,"항상 ⌘ / Ctrl + Enter")].into_iter().map(|(mode,label)|
                        html!{<option value={mode.key()} selected={p.send_shortcut==mode}>{label}</option>})}
                </select>
            </label>
            <label class="option-line">{"새 대화의 권한"}
                <select disabled={!edit || mode_lock.is_some()} aria-describedby={mode_hint.as_ref().map(|_|"mode-reason")} onchange={link.callback(|e|Msg::Set("defaultRuntimeMode",json!(select(e))))}>
                    {for [("approval-required","승인 필요"),("auto-accept-edits","편집 자동 승인"),("auto","자동"),("full-access","전체 접근")].into_iter().map(|(value,label)|
                        html!{<option value={value} disabled={policy.mode_denied(value)} selected={prefs["defaultRuntimeMode"]==value}>{label}</option>})}
                </select>
            </label>
            if let Some(reason)=mode_hint{<small id="mode-reason">{reason}</small>}
            {for [("promptSuggestionsEnabled","다음 메시지 제안"),("guestSharingEnabled","게스트 공유 허용"),
                ("requireConnectDeviceApproval","새 Connect 기기 승인 필요"),("linkedEnvironmentsEnabled","다른 환경 연결")].into_iter().map(|(key,label)|{
                let checked=prefs[key]==true;
                let access=matches!(key,"requireConnectDeviceApproval"|"linkedEnvironmentsEnabled");
                let reason=policy.setting(key);
                let disabled=reason.is_some() || self.pending || p.config.is_null() || !p.session.permits(if access{"access:write"}else{"settings:write"});
                let note=format!("locked-{key}");
                html!{<>
                    <label class="option-line">{label}
                        <input type="checkbox" {disabled} {checked} aria-describedby={reason.as_ref().map(|_|note.clone())} onchange={link.callback(move|_|Msg::Set(key,json!(!checked)))}/>
                    </label>
                    if let Some(reason)=reason{<small id={note}>{reason}</small>}
                </>}
            })}
            <h2>{"현재 세션"}</h2>
            <p>{s(&p.config["environment"],"label")}{" · "}{s(&p.config["environment"],"serverVersion")}</p>
            <small>{format!("{} 만료",time(s(&p.session.auth,"expiresAt")))}</small>
            <div class="bar">
                <button class="failed" onclick={link.callback(|_|Msg::Logout)}>{"이 브라우저 로그아웃"}</button>
            </div>
        </>}
    }
    fn providers(&self, ctx: &Context<Self>) -> Html {
        let p = ctx.props();
        let policy = Policy::from_config(&p.config);
        html! {<>
            <div class="bar"><h2>{"제공자"}</h2>
                if p.session.permits("providers:manage"){
                    <button disabled={self.pending} onclick={ctx.link().callback(|_|Msg::Refresh)}>{"모델 새로고침"}</button>
                }
            </div>
            {for rows(&p.config,"providers").iter().map(|entry|{
                let status=if policy.driver_denied(s(entry,"driver")){"조직 정책으로 사용 불가"}else if entry["enabled"]==false{"꺼짐"}else if entry["installed"]!=true{"설치 필요"}else{"설치됨"};
                html!{<details class="provider">
                    <summary>{s(entry,"displayName")} <small>{format!("{status}  ·  모델 {}개",rows(entry,"models").len())}</small></summary>
                    <p>{s(entry,"message")}</p>
                    <ul>{for rows(entry,"models").iter().map(|m|html!{<li>{s(m,"name")}</li>})}</ul>
                </details>}
            })}
        </>}
    }
    fn devices(&self, ctx: &Context<Self>) -> Html {
        let sessions = rows(&self.clients["payload"], "clientSessions");
        html! {<>
            <h2>{"연결된 기기"}</h2>
            if self.clients.is_null(){ {busy()} }
            {for sessions.iter().map(|v|{
                let key=s(v,"sessionId").to_owned();let client=&v["client"];
                html!{<div class="option-line">
                    <div><strong>{client["label"].as_str().or_else(||client["browser"].as_str()).unwrap_or("기기")}</strong>
                        <p><small>{s(client,"os")}{" · "}{time(s(v,"issuedAt"))}</small></p></div>
                    if v["current"]==true{<small>{"현재 기기"}</small>}
                    else if ctx.props().session.permits("access:write"){
                        <button class="failed" disabled={self.pending} onclick={ctx.link().callback(move|_|Msg::Revoke(key.clone()))}>{"접속 해제"}</button>
                    }
                </div>}
            })}
        </>}
    }
}
impl Component for Settings {
    type Properties = Props;
    type Message = Msg;
    fn create(ctx: &Context<Self>) -> Self {
        let api = &ctx.props().session;
        let feed = api
            .permits("access:read")
            .then(|| {
                api.bus.subscribe(
                    "subscribeAuthAccess",
                    json!({}),
                    ctx.link().callback(Msg::Access),
                )
            })
            .flatten();
        Self {
            tab: 0,
            pending: false,
            error: String::new(),
            theme: theme(),
            clients: Value::Null,
            _feed: feed,
        }
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        let link = ctx.link();
        let api = ctx.props().session.bus.clone();
        match msg {
            Msg::Tab(tab) => {
                self.tab = tab;
                self.error.clear();
            }
            Msg::Theme(value) => {
                if let Ok(Some(store)) = window().local_storage() {
                    let _ = store.set_item("t3-theme", &value);
                }
                self.theme = value;
                apply_theme(&self.theme);
            }
            Msg::Set(key, value) => {
                let policy = Policy::from_config(&ctx.props().config);
                if policy.setting(key).is_some()
                    || key == "defaultRuntimeMode"
                        && policy.mode_denied(value.as_str().unwrap_or_default())
                {
                    return true;
                }
                if key == "defaultRuntimeMode"
                    && value == "full-access"
                    && !window()
                        .confirm_with_message(
                            "새 대화에서 승인 없이 명령과 파일을 사용할 수 있게 할까요?",
                        )
                        .unwrap_or(false)
                {
                    return true;
                }
                self.pending = true;
                self.error.clear();
                link.send_future(async move {
                    Msg::Result(
                        api.request("server.updateSettings", json!({"patch":{(key):value}}))
                            .await,
                    )
                });
            }
            Msg::Refresh => {
                self.pending = true;
                link.send_future(async move {
                    Msg::Result(api.request("server.refreshProviders", json!({})).await)
                });
            }
            Msg::Result(reply) => {
                self.pending = false;
                self.error = reply.err().unwrap_or_default();
            }
            Msg::Access(Ok(data)) => self.clients = data,
            Msg::Access(Err(e)) => self.error = e,
            Msg::Logout => {
                link.send_future(async { Msg::Leave(post("/api/auth/logout", json!({})).await) });
            }
            Msg::Leave(Ok(_)) => {
                if let Ok(Some(storage)) = window().session_storage() {
                    let keys = (0..storage.length().unwrap_or_default())
                        .filter_map(|i| storage.key(i).ok().flatten())
                        .collect::<Vec<_>>();
                    for k in keys {
                        if k.starts_with("t3/draft/")
                            || k.starts_with("t3/file/")
                            || k.starts_with(crate::terminal_tabs::PREFIX)
                            || k.starts_with(crate::diff_repositories::PREFIX)
                        {
                            let _ = storage.remove_item(&k);
                        }
                    }
                }
                let _ = window().location().replace("/pair");
            }
            Msg::Leave(Err(e)) => self.error = e,
            Msg::Revoke(key) => {
                if window()
                    .confirm_with_message("선택한 기기의 세션을 종료할까요?")
                    .unwrap_or(false)
                {
                    self.pending = true;
                    link.send_future(async move {
                        Msg::Result(
                            post("/api/auth/clients/revoke", json!({"sessionId":key})).await,
                        )
                    });
                }
            }
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let p = ctx.props();
        let cb = p.close.clone();
        let close = Callback::from(move |_| cb.emit(()));
        html! {<><div class="shade" onclick={close.clone()}></div>
            <div class="settings-dialog" role="dialog" aria-label="설정">
                <div class="side-head"><strong>{"Code · Rust 설정"}</strong><button class="subtle" onclick={close}>{"닫기"}</button></div>
                <div class="bar tabs">
                    {for ["일반","제공자","기기","음성"].into_iter().enumerate().filter(|(i,_)|match *i{2=>p.session.permits("access:read"),3=>p.session.operate(),_=>true}).map(|(i,label)|
                        html!{<button class={classes!((self.tab==i).then_some("selected"))} onclick={ctx.link().callback(move|_|Msg::Tab(i))}>{label}</button>})}
                </div>
                <div class="section scroll">
                    if let Some(org)=Policy::from_config(&p.config).organization(){
                        <p class="managed-by"><strong>{format!("{org}에서 관리하는 환경입니다.")}</strong></p>
                    }
                    {alert(&self.error)}
                    {match self.tab{1=>self.providers(ctx),2=>self.devices(ctx),3=>html!{<voice::Settings write={p.session.permits("settings:write")}/>},_=>self.general(ctx)}}
                </div>
            </div>
        </>}
    }
}
