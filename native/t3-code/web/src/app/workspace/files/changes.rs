//! A read-only Diff lives inside (not instead of) the file explorer. Switching
//! the preview cannot re-key the editor or change the cwd of file operations.
use super::*;
use crate::diff_repositories::{self as repositories, Repository};

#[derive(Clone, PartialEq)]
pub(super) struct Scope {
    pub environment: String,
    pub project: String,
    pub thread: String,
    pub task: bool,
}

#[derive(Properties, PartialEq)]
pub(super) struct Props {
    pub scope: Scope,
    pub session: Session,
    pub cwd: String,
    pub error: Callback<String>,
}

pub(super) struct Changes {
    serial: u64,
    listing: bool,
    working: bool,
    fallback: bool,
    plain_root: bool,
    key: Option<String>,
    source: String,
    choices: Vec<Repository>,
    branch: bool,
    whitespace: bool,
    items: Value,
}

pub(super) enum Msg {
    Refresh,
    Catalog(u64, Option<Vec<Repository>>),
    Select(String),
    Preview(u64, Reply),
    Branch,
    Whitespace,
}

impl Changes {
    fn read_choice(&mut self, props: &Props) {
        let scope = &props.scope;
        self.key = repositories::key(
            &props.session.auth,
            &scope.environment,
            &scope.project,
            &scope.thread,
        );
        self.source = self
            .key
            .as_ref()
            .and_then(|key| window().session_storage().ok()??.get_item(key).ok()?)
            .unwrap_or_default();
    }

    fn remember(&self) {
        // This tab only. Do not store the resolved task path or diff contents.
        if let Some(key) = &self.key
            && let Ok(Some(storage)) = window().session_storage()
        {
            if self.source.is_empty() {
                let _ = storage.remove_item(key);
            } else {
                let _ = storage.set_item(key, &self.source);
            }
        }
    }

    fn refresh(&mut self, ctx: &Context<Self>) {
        let props = ctx.props();
        self.serial = self.serial.wrapping_add(1);
        self.items = Value::Null;
        self.choices.clear();
        self.listing = false;
        self.working = false;
        self.fallback = false;
        self.plain_root = false;
        if !props.session.permits("filesystem:read") || props.cwd.is_empty() {
            return;
        }
        if props.scope.project.is_empty() || props.scope.environment.is_empty() {
            self.preview(ctx);
            return;
        }
        let api = props.session.bus.clone();
        let serial = self.serial;
        let project = props.scope.project.clone();
        let cwd = props.cwd.clone();
        let task = props.scope.task;
        self.listing = true;
        ctx.link().send_future(async move {
            let folders = api.request("workspace.listFolders", json!({"projectId":project}));
            let mapping = async {
                if task {
                    api.request("workspace.taskFolder", json!({"worktreePath":cwd}))
                        .await
                        .map(Some)
                } else {
                    Ok(None)
                }
            };
            let options = futures_util::future::try_join(folders, mapping)
                .await
                .ok()
                .and_then(|(folders, task)| {
                    repositories::catalog(&project, &cwd, &folders, task.as_ref())
                });
            Msg::Catalog(serial, options)
        });
    }

    fn selected(&self) -> Option<&Repository> {
        if self.plain_root && self.source.is_empty() {
            return self.choices.first();
        }
        self.choices.iter().find(|r| r.source == self.source)
    }

    fn preview(&mut self, ctx: &Context<Self>) {
        let props = ctx.props();
        if self.listing || !props.session.permits("filesystem:read") || props.cwd.is_empty() {
            return;
        }
        let cwd = self.selected().map_or(&props.cwd, |r| &r.cwd);
        let request = json!({"cwd":cwd,
            "sourceKind":if self.branch {"branch-range"} else {"working-tree"},
            "ignoreWhitespace":self.whitespace});
        let api = props.session.bus.clone();
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.items = Value::Null;
        self.working = true;
        ctx.link().send_future(async move {
            Msg::Preview(serial, api.request("review.getDiffPreview", request).await)
        });
    }
}

impl Component for Changes {
    type Properties = Props;
    type Message = Msg;

    fn create(ctx: &Context<Self>) -> Self {
        let mut view = Self {
            serial: 0,
            listing: false,
            working: false,
            fallback: false,
            plain_root: false,
            key: None,
            source: String::new(),
            choices: vec![],
            branch: false,
            whitespace: false,
            items: Value::Null,
        };
        view.read_choice(ctx.props());
        view.refresh(ctx);
        view
    }

    fn changed(&mut self, ctx: &Context<Self>, previous: &Props) -> bool {
        let next = ctx.props();
        // Home recreates its error callback on every stream update. That is
        // not a navigation; never supersede the pending listing on its own.
        if previous.scope == next.scope
            && previous.session == next.session
            && previous.cwd == next.cwd
        {
            return false;
        }
        self.read_choice(next);
        self.refresh(ctx);
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Refresh => self.refresh(ctx),
            Msg::Catalog(serial, _) | Msg::Preview(serial, _) if serial != self.serial => {
                return false;
            }
            Msg::Catalog(_, rows) => {
                self.listing = false;
                self.fallback = rows.is_none();
                if let Some(choices) = rows {
                    self.choices = choices;
                    if !self.source.is_empty()
                        && !self.choices.iter().any(|r| r.source == self.source)
                    {
                        self.source.clear();
                        self.remember();
                    }
                }
                self.preview(ctx);
            }
            Msg::Select(_) | Msg::Branch | Msg::Whitespace if self.listing => return false,
            Msg::Select(source) => {
                if source == self.source
                    || (source.is_empty() && self.plain_root)
                    || (!source.is_empty() && !self.choices.iter().any(|r| r.source == source))
                {
                    return false;
                }
                self.source = source;
                self.remember();
                self.preview(ctx);
            }
            Msg::Branch => {
                self.branch = !self.branch;
                self.preview(ctx);
            }
            Msg::Whitespace => {
                self.whitespace = !self.whitespace;
                self.preview(ctx);
            }
            Msg::Preview(_, response) => {
                self.working = false;
                match response {
                    Ok(items) => self.items = items,
                    // DiffPanel.tsx v0.1.15 uses the first available Git repo
                    // when the thread directory isn't one. Only the host's
                    // exact non-repository response allows this single retry.
                    Err(reason)
                        if reason == "Not a Git repository"
                            && !self.plain_root
                            && self.source.is_empty()
                            && !self.choices.is_empty() =>
                    {
                        self.plain_root = true;
                        self.preview(ctx);
                    }
                    Err(reason) => ctx.props().error.emit(reason),
                }
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let selected = self.selected();
        html! {<div class="explorer">
            if self.plain_root && self.choices.len() == 1 {
                <small class="cut">{format!("저장소 · {}",self.choices[0].name)}</small>
            } else if !self.choices.is_empty() {
                <select class="diff-repository" aria-label="변경 사항 저장소"
                    onchange={link.callback(|e| Msg::Select(select(e)))}>
                    if !self.plain_root {
                        <option value="" selected={self.source.is_empty()}>{"현재 작업 폴더"}</option>
                    }
                    {for self.choices.iter().map(|item|html!{
                        <option value={item.source.clone()} selected={selected == Some(item)}
                            title={item.cwd.clone()}>{&item.name}</option>
                    })}
                </select>
            }
            <div class="bar tabs">
                <button disabled={self.listing} onclick={link.callback(|_|Msg::Branch)}>{if self.branch{"브랜치 비교"}else{"작업 폴더"}}</button>
                <label><input disabled={self.listing} type="checkbox" checked={self.whitespace} onchange={link.callback(|_|Msg::Whitespace)}/>{"공백 제외"}</label>
                <button class="subtle" onclick={link.callback(|_|Msg::Refresh)}>{"새로고침"}</button>
            </div>
            if self.fallback {<small role="status">{"저장소 목록을 확인하지 못해 현재 작업 폴더를 표시합니다."}</small>}
            if self.working || self.listing { {busy()} }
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
