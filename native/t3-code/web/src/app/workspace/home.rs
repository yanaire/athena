use super::*;
mod activity;
mod search;
use crate::awareness::Phase;
use crate::project_scope::{
    active, archived, environment, matches_snapshot, navigation_marker, route,
    select as choose_project,
};
use crate::shortcut::SendShortcut;
use crate::sidebar_search::{Results, normal, retained_thread};
use crate::{
    model_favorites::{self, Completion, Edits},
    model_picker::Catalog,
};
use std::collections::HashMap;
fn now() -> i64 {
    js_sys::Date::now() as i64
}
fn request(row: &Value, phase: Option<Phase>) -> bool {
    phase.is_some_and(Phase::waiting)
        || row["pendingGuestMessageCount"].as_u64().unwrap_or_default() > 0
}
fn subagent_badge(thread: &Value) -> Html {
    let workers = crate::running_subagents(thread);
    if workers == 0 {
        return Html::default();
    }
    let description = format!("서브에이전트 {workers}개 실행 중");
    html! {<span class="subagents" role="img" aria-label={description.clone()} title={description}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
            <rect x="4" y="7" width="16" height="13" rx="3"/>
            <path d="M12 7V3H9M2 12v3m20-3v3M9 12v3m6-3v3"/>
        </svg>
        {workers}
    </span>}
}

#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Panel {
    #[default]
    Closed,
    Files,
    Changes,
    Terminal,
}
#[derive(Clone, Properties, PartialEq)]
pub(super) struct HomeProps {
    pub session: Session,
    pub config: Value,
    pub switched: bool,
}
pub(super) struct Home {
    filter: String,
    waiters: HashMap<String, Phase>,
    visited: Option<(String, String)>,
    _opened: EventListener,
    _clock: gloo_timers::callback::Interval,
    shell: Value,
    config: Value,
    archived: Value,
    archive: bool,
    project: String,
    thread: String,
    search: String,
    search_field: NodeRef,
    hits: Results,
    error: String,
    menu: bool,
    mobile: bool,
    hidden: bool,
    fresh: bool,
    initial: bool,
    settings: bool,
    send_shortcut: SendShortcut,
    suggestions: chat::Dismissals,
    recovery: prompt::Recovery,
    favorites: Edits,
    panel: Panel,
    undo: Option<String>,
    timer: Option<Timeout>,
    _stream: Option<Subscription>,
    _navigation: EventListener,
    _keys: EventListener,
}
pub(super) enum Msg {
    Shell(Reply),
    Star(String, String, String),
    Starred(u64, Reply),
    Pick(String, String),
    New(String),
    History,
    SelectPanel(Panel),
    LastTerminalClosed(String),
    Settings,
    SendShortcut(SendShortcut),
    Visit,
    Clock,
    Filter(String),
    AddTag,
    Search(String),
    Find,
    Results(u64, Reply),
    SearchStep(bool),
    SearchHover(String),
    SearchOpen,
    Menu,
    Close,
    Mobile,
    Toggle,
    Archive,
    Archived(Reply),
    Act(String, Value),
    Done(String, String, Reply),
    Rename,
    Delete,
    Error(String),
    Clear,
}
fn direct_thread(config: &Value) -> Option<String> {
    let win = window();
    let path = win.location().pathname().ok()?;
    let env = environment(config);
    let history = win.history().ok()?;
    let state = history.state().ok()?;
    let selected = route(&path, env, state.as_string().as_deref());
    if selected.is_none() {
        replace("/");
    } else if path.starts_with("/thread/") && state.is_null() {
        // Bind a directly entered, unscoped URL before a later Back action.
        let _ =
            history.replace_state_with_url(&JsValue::from_str(&navigation_marker(env)), "", None);
    }
    selected
}
fn phone() -> bool {
    window()
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .is_some_and(|w| w < 801.)
}
impl Home {
    fn selected(&self) -> &Value {
        let current = record(&self.shell, "threads", &self.thread);
        if !current.is_null() {
            current
        } else {
            record(&self.archived, "threads", &self.thread)
        }
    }
    fn navigate(&mut self, project: String, thread: String, push: bool) {
        self.project = project;
        self.thread = thread;
        self.menu = false;
        self.mobile = false;
        self.fresh = self.thread.is_empty();
        self.error.clear();
        self.settings = false;
        if phone() {
            self.panel = Panel::Closed;
        }
        let path = if self.fresh {
            "/".into()
        } else {
            format!(
                "/thread/{}",
                url::form_urlencoded::byte_serialize(self.thread.as_bytes()).collect::<String>()
            )
        };
        if push && window().location().pathname().as_deref() != Ok(&path) {
            let _ = window().history().and_then(|h| {
                h.push_state_with_url(
                    &JsValue::from_str(&navigation_marker(environment(&self.config))),
                    "",
                    Some(&path),
                )
            });
        }
        self.title();
    }
    fn title(&self) {
        let name = s(self.selected(), "title");
        document().set_title(if name.is_empty() {
            "Code · Rust"
        } else {
            name
        });
    }
    fn pick_initial(&mut self) {
        let current = self.selected();
        let current_project = s(current, "projectId");
        if current.is_object() && self.can_open(current_project, &self.thread) {
            self.project = current_project.to_owned();
            self.title();
            return;
        }
        let next = choose_project(&self.shell, &self.project).unwrap_or_default();
        if current.is_object() || (!self.project.is_empty() && next != self.project) {
            // Never transfer an unsent draft or implicitly reopen a panel
            // in a fallback project when its predecessor is archived.
            if !self.thread.is_empty() {
                replace("/");
            }
            self.fresh = true;
            self.panel = Panel::Closed;
            self.menu = false;
        }
        self.project = next.to_owned();
        if !self.fresh
            && !self.project.is_empty()
            && let Some(item) = rows(&self.shell, "threads").iter().find(|v| {
                v["projectId"] == self.project
                    && v["archivedAt"].is_null()
                    && v["deletedAt"].is_null()
            })
        {
            let thread = s(item, "id").to_owned();
            self.navigate(self.project.clone(), thread, false);
        } else {
            self.thread.clear();
            self.title();
        }
    }
    fn can_start(&self, project: &str) -> bool {
        active(record(&self.shell, "projects", project))
    }
    fn can_open(&self, project: &str, thread: &str) -> bool {
        if self.can_start(project) {
            return true;
        }
        if thread.is_empty() || !archived(record(&self.shell, "projects", project)) {
            return false;
        }
        // Archiving the parent alone doesn't close a live thread. Only the
        // current shell can confirm it; never infer it from search or a URL.
        let current = record(&self.shell, "threads", thread);
        if !current.is_null() {
            return current["projectId"] == project && retained_thread(current);
        }
        // Positively identified archived threads retain the archive reader.
        let row = record(&self.archived, "threads", thread);
        row["projectId"] == project && row["archivedAt"].is_string() && row["deletedAt"].is_null()
    }
    fn archives(&self, ctx: &Context<Self>) {
        let api = ctx.props().session.bus.clone();
        ctx.link().send_future(async move {
            Msg::Archived(
                api.request("orchestration.getArchivedShellSnapshot", json!({}))
                    .await,
            )
        });
    }
    fn writable_catalog(
        config: &Value,
        session: &Session,
        provider: &str,
        slug: &str,
    ) -> Option<Catalog> {
        if !session.operate() || !model_favorites::can_edit(config, &session.auth) {
            return None;
        }
        let catalog = Catalog::load(config, "");
        catalog
            .models
            .iter()
            .any(|m| m.slug == slug && catalog.providers[m.provider].id == provider)
            .then_some(catalog)
    }
    fn save_star(ctx: &Context<Self>, (id, patch): model_favorites::Write) {
        let bus = ctx.props().session.bus.clone();
        ctx.link().send_future(async move {
            Msg::Starred(id, bus.request("server.updateSettings", patch).await)
        });
    }
    fn command(&self, ctx: &Context<Self>, key: String, input: Value) {
        if key.is_empty() {
            return;
        }
        let bus = ctx.props().session.bus.clone();
        let event = s(&input, "type").to_string();
        ctx.link().send_future(async move {
            let reply = bus.command(&key, input).await;
            Msg::Done(key, event, reply)
        });
    }
    fn phase(&self, t: &Value) -> Option<Phase> {
        self.waiters
            .get(s(t, "id"))
            .copied()
            .or_else(|| awareness::phase(t, None))
    }
    fn visible(&self, t: &Value) -> bool {
        if !normal(t) {
            return false;
        }
        if self.archive {
            return true;
        }
        let later = awareness::snoozed(t, now());
        let pending = request(t, self.phase(t));
        match self.filter.as_str() {
            "active" => !later && (!awareness::settled(t) || pending),
            "requests" => !later && pending,
            "unread" => awareness::unread(t),
            "snoozed" => later,
            "settled" => !pending && awareness::settled(t),
            value if value.starts_with("tag:") => {
                rows(t, "tags").iter().any(|tag| tag == &value[4..])
            }
            _ => true,
        }
    }
    fn visit(&mut self, ctx: &Context<Self>) {
        let t = self.selected();
        if !ctx.props().session.operate()
            || self.settings
            || self.thread.is_empty()
            || !t.is_object()
            || !t["archivedAt"].is_null()
            || document().hidden()
        {
            return;
        }
        let stamp = (self.thread.clone(), s(t, "latestRunCompletedAt").to_owned());
        if self.visited.as_ref() == Some(&stamp) {
            return;
        }
        let opened = self
            .visited
            .as_ref()
            .is_none_or(|(id, _)| id != &self.thread);
        let unread = awareness::unread(t);
        self.visited = Some(stamp);
        if !opened && !unread {
            return;
        }
        let mut data = json!({"type":"thread.visit","visitedAt":date(0.),"opened":opened});
        if opened && !self.search.trim().is_empty() {
            data["searchQuery"] = json!(self.search.chars().take(100).collect::<String>());
        }
        self.command(ctx, self.thread.clone(), data);
    }
    fn row(&self, ctx: &Context<Self>, t: &Value, result: Option<usize>) -> Html {
        let key = s(t, "id").to_owned();
        let current = self.thread == key;
        let project = s(t, "projectId").to_owned();
        let target = key.clone();
        let label = s(t, "title");
        let stage = self.phase(t);
        let later = awareness::snoozed(t, now());
        let guest = rows(&t["guestShare"], "messages")
            .iter()
            .filter(|m| m["status"] == "pending")
            .count();
        let state = if later {
            "later"
        } else if request(t, stage) {
            "waiting"
        } else if guest == 0 && stage == Some(Phase::Running) && crate::awaiting_thread(t) {
            "thread-wait"
        } else if stage.is_some_and(|p| !p.finished()) {
            "running"
        } else if awareness::settled(t) {
            "settled"
        } else if awareness::unread(t) {
            "unread"
        } else {
            "seen"
        };
        let highlighted = result.map(|i| self.hits.active() == Some(i));
        let onmousemove = result.map(|_| {
            let id = key.clone();
            ctx.link().callback(move |_| Msg::SearchHover(id.clone()))
        });
        // Like the original, don't move DOM focus away from the combobox.
        let onpointerdown = result.map(|_| Callback::from(|e: PointerEvent| e.prevent_default()));
        let project_title = result.map(|_| s(record(&self.shell, "projects", &project), "title"));
        html! {<button class={classes!("nav-row",current.then_some("selected"))}
            id={result.map(search::result_id)} role={result.map(|_|"option")} tabindex={result.map(|_|"-1")}
            aria-selected={highlighted.map(|selected|selected.to_string())} aria-current={current.then_some("page")}
            {onmousemove} {onpointerdown}
            key={key} title={label.to_owned()} onclick={ctx.link().callback(move|_|Msg::Pick(project.clone(),target.clone()))}>
            <span class={classes!("dot",state)}></span>
            if let Some(name)=project_title {
                <span class="result-text"><span class="cut">{label}</span><small class="cut">{name}</small></span>
            } else {
                <span class="cut">{label}</span>
            }
            {subagent_badge(t)}
            if guest>0{<span class="tag pending">{guest}</span>}
            else if later{<small>{"나중에"}</small>}
            else if let Some(p)=stage.filter(|p|p.waiting()){<small>{p.label()}</small>}
            else if state=="thread-wait"{<small class="thread-wait-label">{"대기 중"}</small>}
            else if t["pinnedAt"].is_string(){<small>{"고정"}</small>}
            else{{activity::render(t)}}
        </button>}
    }
    fn sidebar_tools(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let current = self.project.clone();
        let field_ref = self.search_field.clone();
        let clear = link.callback(move |_| {
            if let Some(input) = field_ref.cast::<HtmlInputElement>() {
                let _ = input.focus();
            }
            Msg::Search(String::new())
        });
        let onkeydown = self.search_keyboard(ctx);
        let active = self.hits.active();
        html! {<div class="nav-tools">
            <div class="thread-search">
                <label>
                    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                        <circle cx="10.5" cy="10.5" r="7.5"/><path d="m16 16 5 5"/>
                    </svg>
                    <input ref={self.search_field.clone()} class="search" type="search" aria-label="대화 검색"
                        role="combobox" aria-autocomplete="list" aria-expanded={active.is_some().to_string()}
                        aria-controls={active.map(|_|search::LIST_ID)} aria-activedescendant={active.map(search::result_id)}
                        placeholder="대화 검색" value={self.search.clone()} {onkeydown} oninput={link.callback(|e|Msg::Search(field(e)))}/>
                </label>
                if !self.search.is_empty(){
                    <button class="subtle" type="button" aria-label="검색어 지우기" title="검색어 지우기" onclick={clear}>
                        <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                            <path d="m6 6 12 12M18 6 6 18"/>
                        </svg>
                    </button>
                }
            </div>
            if ctx.props().session.operate() && self.can_start(&current){
                <button class="subtle new" type="button" aria-label="+ 새 대화" title="현재 프로젝트에 새 대화"
                    onclick={link.callback(move|_|Msg::New(current.clone()))}>
                    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M12 4H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-7M18 3a2.12 2.12 0 0 1 3 3L11 16l-4 1 1-4Z"/>
                    </svg>
                </button>
            }
        </div>}
    }
    fn sidebar(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let data = if self.archive {
            &self.archived
        } else {
            &self.shell
        };
        let mut folders: Vec<_> = rows(&self.shell, "projects")
            .iter()
            .filter(|project| active(project) || archived(project))
            .collect();
        if !self.archive {
            // Like upstream's all-project folders, append archived parents
            // after the live ones without changing order within each set.
            folders.sort_by_key(|project| archived(project));
        }
        let tags = rows(&self.shell, "threads")
            .iter()
            .flat_map(|v| rows(v, "tags"))
            .filter_map(Value::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        html! {<aside class="navigation" aria-label="대화 목록">
            <div class="nav-head">{logo()}
                <button class="mobile-only" onclick={link.callback(|_|Msg::Mobile)}>{"닫기"}</button>
            </div>
            {self.sidebar_tools(ctx)}
            <div class="bar section-head">
                if !self.search.trim().is_empty(){<strong>{"검색 결과"}</strong>}
                else if self.archive{<strong>{"보관함"}</strong>}
                else{
                    <select aria-label="대화 필터" onchange={link.callback(|e|Msg::Filter(select(e)))}>
                        {for [("","모든 대화"),("active","진행 중"),("requests","응답 필요"),("unread","읽지 않음"),("snoozed","나중에 보기"),("settled","정리됨")].into_iter().map(|(value,label)|
                            html!{<option {value} selected={self.filter==value}>{label}</option>})}
                        {for tags.into_iter().map(|tag|{
                            let value=format!("tag:{tag}");
                            let selected=self.filter==value;
                            html!{<option {selected} {value}>{format!("#{tag}")}</option>}
                        })}
                    </select>
                }
                <button class="subtle" onclick={link.callback(|_|Msg::Archive)}>{if self.archive{"돌아가기"}else{"보관함"}}</button>
            </div>
            <activity::Clock>
            if !self.search.trim().is_empty() {
                {self.result_list(ctx)}
            } else {
                <div class="project-list">
                    {for folders.into_iter().map(|project|{
                        let key=s(project,"id").to_owned();
                        let retained=!self.archive && archived(project);
                        let mut items=rows(data,"threads").iter().filter(|v|v["projectId"]==key&&self.visible(v)&&(!retained||retained_thread(v))).collect::<Vec<_>>();
                        if items.is_empty()&&(retained||self.archive||!self.filter.is_empty()){return Html::default();}
                        items.sort_by_key(|v|(v["pinnedAt"].is_null(),awareness::snoozed(v,now()),!request(v,self.phase(v)),awareness::settled(v)));
                        let preferred=items.first().map(|v|s(v,"id").to_owned()).unwrap_or_default();
                        let select=key.clone();let add=key.clone();
                        let pick=link.callback(move|_|Msg::Pick(select.clone(),preferred.clone()));
                        html!{<section class="project" key={key}>
                            <div class="project-name"><button class="cut" onclick={pick} title={s(project,"workspaceRoot").to_string()}>
                                <span class="folder"></span><span class="cut">{s(project,"title")}</span></button>
                                if ctx.props().session.operate()&&active(project){<button class="subtle" aria-label="프로젝트에 대화 추가" onclick={link.callback(move|_|Msg::New(add.clone()))}>{"+"}</button>}
                            </div>
                            {for items.iter().map(|t|self.row(ctx,t,None))}
                        </section>}
                    })}
                    if (self.archive||!self.filter.is_empty())&&!rows(data,"threads").iter().any(|t|self.visible(t)){<p class="empty">{"대화가 없습니다."}</p>}
                </div>
            }
            </activity::Clock>
            <div class="nav-bottom">
                <button class="subtle" onclick={link.callback(|_|Msg::Settings)}>{"설정"}</button>
                <span class="status live">{"연결됨"}</span>
            </div>
        </aside>}
    }
    fn menu(&self, ctx: &Context<Self>, t: &Value) -> Html {
        let act = |label: &str, kind: &str| {
            let thread = self.thread.clone();
            let data = match kind {
                "thread.unsettle" | "thread.unsnooze" => json!({"type":kind,"reason":"user"}),
                "thread.visit" => json!({"type":kind,"visitedAt":date(0.)}),
                "thread.auto-settle.set" => {
                    json!({"type":kind,"enabled":!t["autoSettleDisabledAt"].is_null()})
                }
                "thread.pin" => json!({"type":kind,"orderKey":date(0.)}),
                "thread.snooze" => json!({"type":kind,"snoozedUntil":date(3_600_000.)}),
                _ => json!({"type":kind}),
            };
            html! {<button onclick={ctx.link().callback(move|_|Msg::Act(thread.clone(),data.clone()))}>{label}</button>}
        };
        html! {<>
            <div class="backdrop" onclick={ctx.link().callback(|_|Msg::Close)}></div>
            <div class="popover" role="menu">
                if t["archivedAt"].is_string(){
                    {act("보관함에서 꺼내기","thread.unarchive")}
                }else{
                    <button onclick={ctx.link().callback(|_|Msg::Rename)}>{"이름 변경"}</button>
                    {if t["pinnedAt"].is_null(){act("대화 고정","thread.pin")}else{act("고정 해제","thread.unpin")}}
                    {if t["settledAt"].is_null(){act("처리 완료","thread.settle")}else{act("다시 열기","thread.unsettle")}}
                    {if !awareness::snoozed(t,now()){act("한 시간 후에 알림","thread.snooze")}else{act("나중에 보기 해제","thread.unsnooze")}}
                    if t["latestRunCompletedAt"].is_string(){
                        {if awareness::unread(t){act("읽음으로 표시","thread.visit")}else{act("읽지 않음으로 표시","thread.mark-unread")}}
                    }
                    {act(if t["autoSettleDisabledAt"].is_null(){"자동 정리 끄기"}else{"자동 정리 허용"},"thread.auto-settle.set")}
                    <button onclick={ctx.link().callback(|_|Msg::AddTag)}>{"태그 추가…"}</button>
                    {for rows(t,"tags").iter().filter_map(Value::as_str).map(|name|{
                        let dest=self.thread.clone();let tag=name.to_owned();
                        html!{<button onclick={ctx.link().callback(move|_|Msg::Act(dest.clone(),json!({"type":"thread.tag.set","tag":tag,"tagged":false})))}>
                            {format!("#{} 삭제",name)}</button>}
                    })}
                    {act("보관함으로 이동","thread.archive")}
                }
                <button class="failed" onclick={ctx.link().callback(|_|Msg::Delete)}>{"영구 삭제…"}</button>
            </div>
        </>}
    }
}

impl Component for Home {
    type Message = Msg;
    type Properties = HomeProps;
    fn create(ctx: &Context<Self>) -> Self {
        let link = ctx.link();
        let api = &ctx.props().session.bus;
        let shell = api.subscribe(
            "orchestration.subscribeShell",
            json!({}),
            link.callback(Msg::Shell),
        );
        let config = ctx.props().config.clone();
        let route = direct_thread(&config);
        // On an environment switch, even an identical project and thread ID
        // in the freshly subscribed shell is not a request to open that thread.
        let fresh = ctx.props().switched || route.is_none();
        let thread = if fresh {
            String::new()
        } else {
            route.unwrap_or_default()
        };
        let back = link.callback(|_| Msg::History);
        let navigation = EventListener::new(&window(), "popstate", move |_| back.emit(()));
        let control = link.clone();
        let can_terminal = ctx.props().session.permits("terminal:operate");
        let keys = EventListener::new_with_options(
            &window(),
            "keydown",
            gloo_events::EventListenerOptions::enable_prevent_default(),
            move |event| {
                if let Some(e) = event.dyn_ref::<KeyboardEvent>()
                    && !keyboard::reserved(e)
                    && !e.repeat()
                {
                    if e.key() == "Escape" {
                        control.send_message(Msg::Close);
                    }
                    if e.meta_key() || e.ctrl_key() {
                        match e.key().as_str() {
                            "b" => {
                                e.prevent_default();
                                control.send_message(Msg::Toggle);
                            }
                            "," => {
                                e.prevent_default();
                                control.send_message(Msg::Settings);
                            }
                            "\x60" if can_terminal => {
                                e.prevent_default();
                                control.send_message(Msg::SelectPanel(Panel::Terminal));
                            }
                            _ => {}
                        }
                    }
                }
            },
        );
        let visible = link.callback(|_| Msg::Visit);
        let opened = EventListener::new(&document(), "visibilitychange", move |_| visible.emit(()));
        let clock = link.callback(|_| Msg::Clock);
        let clock = gloo_timers::callback::Interval::new(30_000, move || clock.emit(()));
        Self {
            _opened: opened,
            _clock: clock,
            filter: String::new(),
            visited: None,
            waiters: HashMap::new(),
            shell: Value::Null,
            config,
            project: String::new(),
            thread,
            search: String::new(),
            search_field: NodeRef::default(),
            hits: Results::default(),
            archived: Value::Null,
            error: String::new(),
            menu: false,
            mobile: false,
            archive: false,
            hidden: false,
            fresh,
            initial: true,
            send_shortcut: keyboard::saved(),
            suggestions: Default::default(),
            recovery: Default::default(),
            favorites: Edits::default(),
            settings: window().location().pathname().ok().as_deref() == Some("/settings"),
            panel: Panel::Closed,
            undo: None,
            timer: None,
            _stream: shell,
            _navigation: navigation,
            _keys: keys,
        }
    }
    fn changed(&mut self, ctx: &Context<Self>, _: &HomeProps) -> bool {
        self.config = ctx.props().config.clone();
        self.favorites.sync(&self.config);
        true
    }
    fn rendered(&mut self, _: &Context<Self>, _: bool) {
        self.reveal_result();
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Shell(Ok(data)) => {
                let env = environment(&self.config);
                if (!data["environmentId"].is_null() && data["environmentId"] != env)
                    || !matches_snapshot(&data["snapshot"], env)
                {
                    return false;
                }
                self.shell = data["snapshot"].clone();
                let all = rows(&self.shell, "threads");
                let children = awareness::child_waits(all.iter());
                self.waiters = all
                    .iter()
                    .filter_map(|v| {
                        let key = s(v, "id");
                        Some((
                            key.to_owned(),
                            awareness::phase(v, Some(*children.get(key)?))?,
                        ))
                    })
                    .collect();
                if let Some(tag) = self.filter.strip_prefix("tag:")
                    && !all.iter().any(|v| rows(v, "tags").iter().any(|t| t == tag))
                {
                    self.filter.clear();
                }
                let was_initial = std::mem::take(&mut self.initial);
                if self.thread.is_empty() || !self.selected().is_null() {
                    self.pick_initial();
                } else if was_initial {
                    self.archives(ctx);
                } else if (!self.archive && !self.fresh)
                    || (!self.project.is_empty() && !self.can_start(&self.project))
                {
                    self.pick_initial();
                }
                if !self.search.trim().is_empty() {
                    self.hits.retain_scope(&self.shell);
                    self.find(ctx);
                }
            }
            Msg::Star(env, provider, slug) => {
                if self.config["environment"]["environmentId"] == env
                    && let Some(catalog) =
                        Self::writable_catalog(&self.config, &ctx.props().session, &provider, &slug)
                    && let Some(request) =
                        self.favorites.start(&catalog.favorites, &provider, &slug)
                {
                    Self::save_star(ctx, request);
                }
                return false;
            }
            Msg::Starred(id, result) => {
                // The original tab might have closed or switched threads.
                // Only the settings stream updates the visible catalog.
                match self.favorites.finish(
                    id,
                    &self.config,
                    &result.unwrap_or_default(),
                    |provider, slug| {
                        Self::writable_catalog(&self.config, &ctx.props().session, provider, slug)
                            .is_some()
                    },
                ) {
                    Completion::Done => return false,
                    Completion::Send(request) => {
                        Self::save_star(ctx, request);
                        return false;
                    }
                    Completion::Failed => {
                        self.error = "즐겨찾기를 저장하지 못했습니다. 다시 시도하세요.".into()
                    }
                }
            }
            Msg::Shell(Err(msg)) | Msg::Archived(Err(msg)) | Msg::Error(msg) => self.error = msg,
            Msg::History => {
                self.thread = direct_thread(&self.config).unwrap_or_default();
                self.fresh = self.thread.is_empty();
                self.pick_initial();
                self.mobile = false;
            }
            Msg::New(project) => {
                if !ctx.props().session.operate() || !self.can_start(&project) {
                    return false;
                }
                self.archive = false;
                self.clear_search();
                self.navigate(project, String::new(), true);
            }
            Msg::Pick(project, thread) => {
                if !self.can_open(&project, &thread) {
                    return false;
                }
                self.hits.select(&thread);
                self.navigate(project, thread, true);
                self.visited = None;
            }
            Msg::Filter(value) => self.filter = value,
            Msg::Visit => {
                self.visit(ctx);
                return false;
            }
            Msg::Clock => {
                if !rows(&self.shell, "threads")
                    .iter()
                    .any(|v| !v["snoozedUntil"].is_null())
                {
                    return false;
                }
            }
            Msg::AddTag => {
                self.menu = false;
                if let Ok(Some(input)) = window().prompt_with_message("새 태그를 입력하세요.")
                    && !input.trim().is_empty()
                {
                    if input.encode_utf16().count() > 64 || input.chars().any(char::is_control) {
                        self.error = "태그는 한 줄, 64자 이내로 입력하세요.".into();
                    } else {
                        self.command(
                            ctx,
                            self.thread.clone(),
                            json!({"type":"thread.tag.set","tag":input.trim(),"tagged":true}),
                        );
                    }
                }
            }
            Msg::Search(query) => {
                self.search = query;
                let search = ctx.link().callback(|_| Msg::Find);
                self.hits.clear();
                self.timer = (!self.search.trim().is_empty())
                    .then(|| Timeout::new(220, move || search.emit(())));
            }
            Msg::Find if !self.search.trim().is_empty() => self.find(ctx),
            Msg::Results(ticket, result) if self.hits.accepts(ticket) => match result {
                Ok(items) => self.hits.update(items, &self.shell),
                Err(err) => {
                    self.hits.clear();
                    self.error = err;
                }
            },
            Msg::SearchStep(down) => self.hits.step(down),
            Msg::SearchHover(id) => return self.hits.select(&id),
            Msg::SearchOpen => {
                let Some(row) = self.hits.current() else {
                    return false;
                };
                let project = s(row, "projectId");
                if !self.can_open(project, s(row, "id")) {
                    return false;
                }
                self.navigate(project.to_owned(), s(row, "id").to_owned(), true);
                self.visited = None;
            }
            Msg::Find | Msg::Results(..) => return false,
            Msg::Menu => self.menu = !self.menu,
            Msg::Close => {
                if self.settings {
                    self.settings = false;
                } else if self.menu {
                    self.menu = false;
                } else if self.mobile {
                    self.mobile = false;
                } else {
                    self.panel = Panel::Closed;
                }
            }
            Msg::Toggle => {
                if phone() {
                    self.mobile = !self.mobile
                } else {
                    self.hidden = !self.hidden
                }
            }
            Msg::Mobile => self.mobile = !self.mobile,
            Msg::SendShortcut(mode) => {
                self.send_shortcut = mode;
                keyboard::save(mode);
            }
            Msg::Settings => {
                self.settings = !self.settings;
                self.mobile = false;
            }
            Msg::LastTerminalClosed(route) => {
                // Unlike Escape, a delayed acknowledgement must never dismiss
                // a settings dialog, another panel or a different thread.
                let project = record(&self.shell, "projects", &self.project);
                let cwd = self.selected()["worktreePath"]
                    .as_str()
                    .unwrap_or_else(|| s(project, "workspaceRoot"));
                if self.panel != Panel::Terminal
                    || !ctx.props().session.permits("terminal:operate")
                    || files::terminal_scope(
                        &ctx.props().session,
                        s(&self.config["environment"], "environmentId"),
                        &self.project,
                        &self.thread,
                        cwd,
                    ) != route
                {
                    return false;
                }
                self.panel = Panel::Closed;
            }
            Msg::SelectPanel(panel) => {
                if self.project.is_empty() {
                    return false;
                }
                self.panel = if self.panel == panel {
                    Panel::Closed
                } else {
                    panel
                }
            }
            Msg::Archive => {
                self.archive = !self.archive;
                self.clear_search();
                if self.archive {
                    self.archives(ctx);
                }
            }
            Msg::Archived(Ok(data)) => {
                if !matches_snapshot(&data, environment(&self.config)) {
                    return false;
                }
                self.archived = data;
                self.pick_initial();
            }
            Msg::Act(thread, input) => {
                self.menu = false;
                self.command(ctx, thread, input);
            }
            Msg::Rename => {
                self.menu = false;
                let title = s(self.selected(), "title");
                if let Ok(Some(new)) = window().prompt_with_message_and_default("대화 이름", title)
                    && !new.trim().is_empty()
                    && new.trim() != title
                {
                    self.command(
                        ctx,
                        self.thread.clone(),
                        json!({"type":"thread.metadata.update","title":new.trim()}),
                    );
                }
            }
            Msg::Delete => {
                self.menu = false;
                if window()
                    .confirm_with_message("이 대화와 기록을 영구 삭제할까요?")
                    .unwrap_or_default()
                {
                    self.command(ctx, self.thread.clone(), json!({"type":"thread.delete"}));
                }
            }
            Msg::Done(key, kind, Ok(_)) => {
                if kind == "thread.archive" {
                    self.undo = Some(key.clone());
                }
                if matches!(kind.as_str(), "thread.delete" | "thread.archive") && key == self.thread
                {
                    self.thread.clear();
                    self.fresh = false;
                    self.pick_initial();
                }
                if kind == "thread.unarchive" {
                    self.undo = None;
                    self.archive = false;
                    let project = s(record(&self.archived, "threads", &key), "projectId");
                    self.navigate(
                        if project.is_empty() {
                            self.project.clone()
                        } else {
                            project.into()
                        },
                        key,
                        true,
                    );
                }
                if matches!(
                    kind.as_str(),
                    "thread.delete" | "thread.archive" | "thread.unarchive"
                ) {
                    self.archives(ctx);
                }
            }
            Msg::Done(_, _, Err(reason)) => self.error = reason,
            Msg::Clear => {
                self.undo = None;
                self.error.clear();
            }
        }
        self.visit(ctx);
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        if self.shell.is_null() {
            return html! {<div class="loading">{if self.error.is_empty(){busy()}else{alert(&self.error)}}</div>};
        }
        let session = &ctx.props().session;
        let link = ctx.link();
        let t = self.selected();
        let project = record(&self.shell, "projects", &self.project);
        let cwd = t["worktreePath"]
            .as_str()
            .unwrap_or_else(|| s(project, "workspaceRoot"));
        let title = t["title"].as_str().unwrap_or("새 대화");
        let status = !self.error.is_empty() || self.undo.is_some();
        let locked = !session.operate();
        let open = self.panel != Panel::Closed;
        let tools = |panel, label: &'static str| {
            let selected = self.panel == panel;
            html! {<button class={classes!(selected.then_some("selected"))} aria-pressed={selected.to_string()}
            onclick={link.callback(move|_|Msg::SelectPanel(panel))}>{label}</button>}
        };
        html! {<div class={classes!("home",self.mobile.then_some("nav-open"),self.hidden.then_some("nav-hidden"),open.then_some("panel-open"))}>
            if self.mobile{<div class="sidebar-shadow" onclick={link.callback(|_|Msg::Mobile)}></div>}
            {self.sidebar(ctx)}
            <div class="work">
                <header>
                    <button class="subtle side-toggle" aria-label="사이드바 전환" onclick={link.callback(|_|Msg::Toggle)}>{"☰"}</button>
                    <span class="cut project-title">{s(project,"title")}</span>
                    <span class="cut title">{title}</span>
                    if locked{<span class="tag">{"읽기 전용"}</span>}
                    if !locked&&!self.thread.is_empty(){
                        <div class="menu-parent">
                            <button aria-label="대화 메뉴" class="subtle" onclick={link.callback(|_|Msg::Menu)}>{"•••"}</button>
                            if self.menu{ {self.menu(ctx,t)} }
                        </div>
                    }
                    <div class="modes">
                        if !project.is_null()&&session.permits("filesystem:read"){ {tools(Panel::Files,"파일")} {tools(Panel::Changes,"변경")} }
                        if !project.is_null()&&session.permits("terminal:operate"){ {tools(Panel::Terminal,"터미널")} }
                    </div>
                </header>
                if status{
                    <div class="notice">
                        if self.error.is_empty(){
                            <span>{"대화를 보관했습니다."}</span>
                            if let Some(key)=self.undo.clone(){
                                <button class="subtle" onclick={link.callback(move|_|Msg::Act(key.clone(),json!({"type":"thread.unarchive"})))}>{"되돌리기"}</button>
                            }
                        }else{<span role="alert">{&self.error}</span>}
                        <button class="subtle" aria-label="알림 닫기" onclick={link.callback(|_|Msg::Clear)}>{"×"}</button>
                    </div>
                }
                <div class="stage">
                    if self.project.is_empty()||project.is_null(){<div class="loading">{"사용할 프로젝트를 열어 주세요."}</div>}
                    else{
                        <chat::Chat send_shortcut={self.send_shortcut} key={json!([session.auth["sessionId"],self.config["environment"]["environmentId"],self.project,self.thread]).to_string()} session={session.clone()} project={project.clone()}
                            summary={t.clone()} suggestions={self.suggestions.clone()} recovery={self.recovery.clone()}
                            onstar={link.callback(|(environment,provider,model)|Msg::Star(environment,provider,model))}
                            config={self.config.clone()} thread={self.thread.clone()} onpick={link.callback(|(p,t)|Msg::Pick(p,t))} error={link.callback(Msg::Error)}/>
                        if open{
                            <files::Side session={session.clone()} panel={self.panel} cwd={cwd.to_owned()}
                                closed_terminal={link.callback(Msg::LastTerminalClosed)}
                                task={t["worktreePath"].is_string()}
                                environment={s(&self.config["environment"],"environmentId").to_owned()}
                                thread={self.thread.clone()} project={self.project.clone()} close={link.callback(|_|Msg::Close)} error={link.callback(Msg::Error)}/>
                        }
                    }
                </div>
            </div>
            if self.settings{
                <tools::Settings send_shortcut={self.send_shortcut} on_shortcut={link.callback(Msg::SendShortcut)} session={session.clone()} config={self.config.clone()} close={link.callback(|_|Msg::Close)}/>
            }
        </div>}
    }
}
