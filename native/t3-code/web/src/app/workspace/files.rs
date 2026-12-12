use super::*;
use home::Panel;
mod terminal;

#[derive(Properties, PartialEq)]
pub(super) struct Props {
    pub session: Session,
    pub panel: Panel,
    pub cwd: String,
    pub environment: String,
    pub project: String,
    pub thread: String,
    pub close: Callback<()>,
    pub error: Callback<String>,
}
#[function_component(Side)]
pub(super) fn side(props: &Props) -> Html {
    let title = match props.panel {
        Panel::Terminal => "터미널",
        Panel::Files => "파일",
        Panel::Changes => "변경 사항",
        _ => return Html::default(),
    };
    let close = props.close.clone();
    let session = props.session.clone();
    let cwd = props.cwd.clone();
    let thread = props.thread.clone();
    let error = props.error.clone();
    let key = format!("{thread}@{cwd}");
    html! {<section class="side-panel">
        <div class="side-head"><strong>{title}</strong>
            <button class="subtle" aria-label="패널 닫기" onclick={Callback::from(move|_|close.emit(()))}>{"×"}</button>
        </div>
        {match props.panel{
            Panel::Terminal if thread.is_empty()=>html!{<p class="empty">{"첫 메시지를 보낸 뒤 터미널을 사용할 수 있습니다."}</p>},
            Panel::Terminal=>{
                let environment=props.environment.clone();
                let identity=json!([session.auth["sessionId"], environment, props.project, thread, cwd]).to_string();
                let preference=crate::terminal_tabs::key(&session.auth,&environment,&props.project,&thread);
                html!{<terminal::Terminal key={identity} {environment} {preference} {thread} {cwd} {session} {error}/>}
            },
            Panel::Files|Panel::Changes=>html!{<Explorer {key} {session} {cwd} {error} diff={props.panel==Panel::Changes}/>},
            _=>Html::default()
        }}
    </section>}
}
#[derive(PartialEq, Properties)]
struct Params {
    session: Session,
    cwd: String,
    error: Callback<String>,
    diff: bool,
}
struct Explorer {
    directory: String,
    query: String,
    items: Value,
    file: Value,
    text: String,
    working: bool,
    generation: u32,
    branch: bool,
    nowrap: bool,
    _guard: Option<EventListener>,
    delay: Option<Timeout>,
}
enum Msg {
    Directory(String),
    Search(String),
    Refresh,
    Open(String),
    Read(u32, Reply),
    List(u32, Reply),
    Saved(Reply),
    Type(String),
    Save,
    Back,
    Branch,
    Whitespace,
    New,
}
impl Explorer {
    fn dirty(&self) -> bool {
        self.file.is_object() && self.text != s(&self.file, "contents")
    }
    fn stash(&mut self, ctx: &Context<Self>) {
        let key = format!(
            "t3/file/{}/{}/{}",
            s(&ctx.props().session.auth, "sessionId"),
            ctx.props().cwd,
            s(&self.file, "relativePath")
        );
        if let Ok(Some(storage)) = window().session_storage() {
            if self.dirty() {
                let value = json!({"revision":self.file["revision"],"text":self.text});
                let _ = storage.set_item(&key, &value.to_string());
            } else {
                let _ = storage.remove_item(&key);
            }
        }
        if self.dirty() && self._guard.is_none() {
            self._guard = Some(EventListener::new(
                &window(),
                "beforeunload",
                move |event| {
                    event.prevent_default();
                },
            ));
        } else if !self.dirty() {
            self._guard = None;
        }
    }
    fn leave(&mut self, ctx: &Context<Self>) -> bool {
        if self.dirty()
            && !window()
                .confirm_with_message("저장하지 않은 변경을 취소할까요?")
                .unwrap_or(false)
        {
            return false;
        }
        if self.dirty() {
            self.text = s(&self.file, "contents").to_owned();
            self.stash(ctx);
        }
        self.file = Value::Null;
        self.text.clear();
        true
    }
    fn refresh(&mut self, ctx: &Context<Self>) {
        let props = ctx.props();
        let api = props.session.bus.clone();
        let cwd = &props.cwd;
        let (method, data) = if props.diff {
            (
                "review.getDiffPreview",
                json!({"cwd":cwd,"sourceKind":if self.branch{"branch-range"}else{"working-tree"},"ignoreWhitespace":self.nowrap}),
            )
        } else if !self.query.trim().is_empty() {
            (
                "projects.searchEntries",
                json!({"cwd":cwd,"query":self.query.trim(),"limit":300}),
            )
        } else {
            (
                "projects.listEntries",
                json!({"cwd":cwd,"directoryPath":self.directory}),
            )
        };
        self.generation = self.generation.wrapping_add(1);
        self.working = true;
        let generation = self.generation;
        ctx.link()
            .send_future(async move { Msg::List(generation, api.request(method, data).await) });
    }
    fn open(&mut self, ctx: &Context<Self>, path: &str, create: bool) {
        let api = ctx.props().session.bus.clone();
        let data = json!({"cwd":ctx.props().cwd,"relativePath":path,"allowMissing":create});
        self.generation = self.generation.wrapping_add(1);
        self.working = true;
        let generation = self.generation;
        ctx.link().send_future(async move {
            Msg::Read(generation, api.request("projects.readFile", data).await)
        });
    }
    fn writable(&self, ctx: &Context<Self>) -> bool {
        ctx.props().session.permits("filesystem:write")
            && self.file["readOnly"] != true
            && self.file["truncated"] != true
            && self.file["lossy"] != true
    }
    fn editor(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let write = self.writable(ctx);
        html! {<div class="editor">
            <div class="bar">
                <button class="subtle" onclick={link.callback(|_|Msg::Back)}>{"← 목록"}</button>
                <span class="cut">{s(&self.file,"relativePath")}</span>
                if write{<button class="primary" disabled={self.working||!self.dirty()} onclick={link.callback(|_|Msg::Save)}>{"저장"}</button>}
                else{<small>{"읽기 전용"}</small>}
            </div>
            if self.file["truncated"]==true{<small>{"큰 파일의 앞부분만 표시됩니다."}</small>}
            <textarea aria-label="파일 내용" spellcheck="false" readonly={!write||self.working} wrap="off" value={self.text.clone()}
                onkeydown={link.batch_callback(|e:KeyboardEvent|{
                    if !keyboard::reserved(&e)&&!e.repeat()&&(e.ctrl_key()||e.meta_key())&&e.key()=="s"{e.prevent_default();Some(Msg::Save)}else{None}
                })} oninput={link.callback(|e|Msg::Type(textarea(e)))}/>
            <div class="bar"><small>{format!("{}줄",self.text.lines().count())}</small>
                if self.dirty(){<small>{"저장하지 않은 변경"}</small>}
                <button class="subtle" onclick={link.callback(|_|Msg::Refresh)}>{"다시 읽기"}</button>
            </div>
        </div>}
    }
    fn diff(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        html! {<div class="explorer">
            <div class="bar tabs">
                <button onclick={link.callback(|_|Msg::Branch)}>{if self.branch{"브랜치 비교"}else{"작업 폴더"}}</button>
                <label><input type="checkbox" checked={self.nowrap} onchange={link.callback(|_|Msg::Whitespace)}/>{"공백 제외"}</label>
                <button class="subtle" onclick={link.callback(|_|Msg::Refresh)}>{"새로고침"}</button>
            </div>
            if self.working{ {busy()} }
            <div class="scroll">
                {for rows(&self.items,"sources").iter().map(|source|{
                    let diff=s(source,"diff");
                    html!{<>
                        <strong>{s(source,"title")}</strong>
                        if diff.is_empty(){<p class="empty">{"변경된 파일이 없습니다."}</p>}
                        else{<pre class="diff">{for diff.lines().map(|line|{
                            let class=if line.starts_with('+'){"addition"}else if line.starts_with('-'){"deletion"}else if line.starts_with("@@"){"hunk"}else{""};
                            html!{<span {class}>{line}{"\n"}</span>}
                        })}</pre>}
                    </>}
                })}
            </div>
        </div>}
    }
}
impl Component for Explorer {
    type Properties = Params;
    type Message = Msg;
    fn create(ctx: &Context<Self>) -> Self {
        let mut view = Self {
            directory: String::new(),
            query: String::new(),
            items: Value::Null,
            file: Value::Null,
            text: String::new(),
            working: false,
            generation: 0,
            branch: false,
            nowrap: false,
            _guard: None,
            delay: None,
        };
        view.refresh(ctx);
        view
    }
    fn changed(&mut self, ctx: &Context<Self>, _: &Params) -> bool {
        self.refresh(ctx);
        true
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Directory(dir) => {
                self.query.clear();
                self.directory = dir;
                self.refresh(ctx);
            }
            Msg::Search(query) => {
                self.query = query;
                let callback = ctx.link().callback(|_| Msg::Refresh);
                self.delay = Some(Timeout::new(160, move || callback.emit(())));
            }
            Msg::Branch => {
                self.branch = !self.branch;
                self.refresh(ctx);
            }
            Msg::Whitespace => {
                self.nowrap = !self.nowrap;
                self.refresh(ctx);
            }
            Msg::Refresh => {
                if self.file.is_object() && !ctx.props().diff {
                    let path = s(&self.file, "relativePath").to_string();
                    if self.leave(ctx) {
                        self.open(ctx, &path, false);
                    }
                } else {
                    self.refresh(ctx);
                }
            }
            Msg::New => {
                let prefix = if self.directory.is_empty() {
                    String::new()
                } else {
                    format!("{}/", self.directory)
                };
                if let Ok(Some(path)) =
                    window().prompt_with_message_and_default("새 파일의 상대 경로", &prefix)
                    && !path.trim().is_empty()
                {
                    self.open(ctx, path.trim(), true);
                }
            }
            Msg::Open(path) => {
                self.delay = None;
                self.open(ctx, &path, false);
            }
            Msg::Read(g, r) | Msg::List(g, r) if g != self.generation => {
                drop(r);
                return false;
            }
            Msg::Read(_, Ok(file)) => {
                self.working = false;
                self.text = s(&file, "contents").into();
                let key = format!(
                    "t3/file/{}/{}/{}",
                    s(&ctx.props().session.auth, "sessionId"),
                    ctx.props().cwd,
                    s(&file, "relativePath")
                );
                if let Ok(Some(store)) = window().session_storage()
                    && let Ok(Some(raw)) = store.get_item(&key)
                    && let Ok(data) = serde_json::from_str::<Value>(&raw)
                    && file["revision"] == data["revision"]
                    && data["text"].is_string()
                {
                    self.text = s(&data, "text").into();
                }
                self.file = file;
            }
            Msg::List(_, Ok(data)) => {
                self.working = false;
                self.items = data;
            }
            Msg::Read(_, Err(e)) | Msg::List(_, Err(e)) | Msg::Saved(Err(e)) => {
                self.working = false;
                ctx.props().error.emit(e);
            }
            Msg::Saved(Ok(_)) => {
                self.working = false;
                self.file["contents"] = json!(self.text);
                self.stash(ctx);
                let path = s(&self.file, "relativePath").to_owned();
                self.open(ctx, &path, false);
            }
            Msg::Type(text) => {
                self.text = text;
                self.stash(ctx);
            }
            Msg::Save if !self.working && self.dirty() && self.writable(ctx) => {
                let data = json!({"cwd":ctx.props().cwd,"relativePath":self.file["relativePath"],"contents":self.text,
                    "expectedRevision":self.file["revision"],"createOnly":self.file["exists"]==false});
                self.working = true;
                let api = ctx.props().session.bus.clone();
                ctx.link().send_future(async move {
                    Msg::Saved(api.request("projects.writeFile", data).await)
                });
            }
            Msg::Save => return false,
            Msg::Back => {
                if self.leave(ctx) {
                    self.refresh(ctx);
                }
            }
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        if ctx.props().diff {
            return self.diff(ctx);
        }
        if self.file.is_object() {
            return self.editor(ctx);
        }
        let link = ctx.link();
        let parent = self
            .directory
            .rsplit_once('/')
            .map(|v| v.0.to_owned())
            .unwrap_or_default();
        html! {<div class="explorer">
            <div class="bar">
                <input type="search" aria-label="파일 검색" placeholder="파일 검색" value={self.query.clone()} oninput={link.callback(|e|Msg::Search(field(e)))}/>
                if ctx.props().session.permits("filesystem:write"){<button onclick={link.callback(|_|Msg::New)}>{"+ 파일"}</button>}
                <button class="subtle" onclick={link.callback(|_|Msg::Refresh)}>{"새로고침"}</button>
            </div>
            if self.working{ {busy()} }
            <div class="scroll">
                if !self.directory.is_empty(){<button class="file-row" onclick={link.callback(move|_|Msg::Directory(parent.clone()))}>{format!("←  {}",self.directory)}</button>}
                {for rows(&self.items,"entries").iter().map(|item|{
                    let folder=item["kind"]=="directory";
                    let path=s(item,"path").to_owned();
                    let label=if self.query.is_empty(){path.rsplit('/').next().unwrap_or(&path)}else{&path}.to_owned();
                    html!{<button class="file-row" title={path.clone()}
                        onclick={link.callback(move|_|if folder{Msg::Directory(path.clone())}else{Msg::Open(path.clone())})}>
                        if folder{<span class="folder"></span>}else{<span class="file-symbol"></span>}
                        <span class="cut">{label}</span>
                    </button>}
                })}
                if self.items["truncated"]==true{<small>{"결과가 많습니다. 검색 범위를 좁혀 주세요."}</small>}
            </div>
        </div>}
    }
}
