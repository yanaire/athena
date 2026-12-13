//! A read-only Diff lives inside (not instead of) the file explorer. Switching
//! the preview cannot re-key the editor or change the cwd of file operations.
use super::*;
use crate::diff_commits::Mode;
use crate::diff_folds::Folds;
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
    mode: Mode,
    whitespace: bool,
    items: Value,
    folds: Folds,
}

pub(super) enum Msg {
    Refresh,
    Catalog(u64, Option<Vec<Repository>>),
    Select(String),
    Preview(u64, Reply),
    Scope(bool),
    Commits,
    History(u64, Reply),
    ChooseCommit(String),
    Whitespace,
    Fold(u64, Option<usize>),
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
        self.mode.leave_checkout();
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

    fn cwd<'a>(&'a self, props: &'a Props) -> &'a str {
        self.selected().map_or(&props.cwd, |r| &r.cwd)
    }

    fn can_list_commits(&self, props: &Props) -> bool {
        !self.listing
            && !self.working
            && !self.fallback
            && !props.cwd.is_empty()
            && !props.scope.thread.is_empty()
            && !props.scope.project.is_empty()
            && !props.scope.environment.is_empty()
            && props.session.permits("filesystem:read")
    }

    // Unlike the eager original, this only queries history on user intent.
    fn list_commits(&mut self, ctx: &Context<Self>) {
        let props = ctx.props();
        let input = json!({"cwd":self.cwd(props)});
        let api = props.session.bus.clone();
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.items = Value::Null;
        self.mode = Mode::Loading;
        ctx.link().send_future(async move {
            Msg::History(serial, api.request("review.getBranchCommits", input).await)
        });
    }

    fn commit_control(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        match &self.mode {
            Mode::Loading => html! {<small role="status">{"커밋 목록을 불러오는 중…"}</small>},
            Mode::Failed => html! {<div class="bar">
                <small role="status">{"커밋 정보를 확인할 수 없습니다."}</small>
                <button onclick={link.callback(|_|Msg::Commits)}>{"다시 시도"}</button>
            </div>},
            Mode::Commits { rows, .. } if rows.is_empty() => {
                html! {<small role="status">{"비교할 브랜치 커밋이 없습니다."}</small>}
            }
            Mode::Commits {
                rows,
                selected,
                truncated,
            } => html! {<>
                <select class="diff-repository" aria-label="비교할 커밋"
                    onchange={link.callback(|e| Msg::ChooseCommit(select(e)))}>
                    <option value="" disabled=true selected={selected.is_none()}>{"커밋 선택"}</option>
                    {for rows.iter().enumerate().map(|(index,row)|html!{
                        <option value={row.sha.clone()} title={row.date.clone()} selected={*selected==Some(index)}>
                            {format!("{} · {}", &row.sha[..7], row.subject)}
                        </option>
                    })}
                </select>
                if *truncated {<small>{"최근 커밋 200개까지만 표시합니다."}</small>}
            </>},
            _ => Html::default(),
        }
    }

    fn diff(&self, ctx: &Context<Self>, source: &Value) -> Html {
        let text = s(source, "diff");
        let files = self.folds.files();
        let serial = self.serial;
        let link = ctx.link();
        html! {<>
            <div class="diff-heading">
                <strong>{s(source,"title")}</strong>
                if files.len() > 1 {
                    <small>{format!("파일 {}개",files.len())}</small>
                    <button type="button" class="subtle" onclick={link.callback(move |_| Msg::Fold(serial,None))}>
                        {if self.folds.all_collapsed() { "모두 펼치기" } else { "모두 접기" }}
                    </button>
                }
            </div>
            if text.is_empty() { <p class="empty">{"변경된 파일이 없습니다."}</p> }
            else if files.is_empty() { {patch(text)} }
            else {
                {for files.iter().enumerate().map(|(index,file)| {
                    let collapsed = self.folds.collapsed(file);
                    let label = if collapsed { "펼치기" } else { "접기" };
                    html!{<section class="diff-file" key={file.path.clone()}>
                        <button type="button" class="diff-toggle" title={file.path.clone()}
                            aria-label={format!("{} {label}",file.path)} aria-expanded={(!collapsed).to_string()}
                            onclick={link.callback(move |_| Msg::Fold(serial,Some(index)))}>
                            <span aria-hidden="true">{if collapsed {"▸"} else {"▾"}}</span>
                            <bdi class="cut" dir="ltr">{&file.path}</bdi>
                            <span class="diff-added">{format!("+{}",file.additions)}</span>
                            <span class="diff-removed">{format!("−{}",file.deletions)}</span>
                        </button>
                        if !collapsed { {patch(&text[file.range.clone()])} }
                    </section>}
                })}
            }
        </>}
    }

    fn preview(&mut self, ctx: &Context<Self>) {
        let props = ctx.props();
        if self.listing || !props.session.permits("filesystem:read") || props.cwd.is_empty() {
            return;
        }
        let Some(request) = self.mode.preview(self.cwd(props), self.whitespace) else {
            return;
        };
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
            mode: Mode::Working,
            whitespace: false,
            items: Value::Null,
            folds: Folds::default(),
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
        self.folds = Folds::default();
        self.read_choice(next);
        self.refresh(ctx);
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Fold(serial, index) => {
                return serial == self.serial && !self.items.is_null() && self.folds.toggle(index);
            }
            Msg::Refresh => self.refresh(ctx),
            Msg::Catalog(serial, _) | Msg::Preview(serial, _) | Msg::History(serial, _)
                if serial != self.serial =>
            {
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
            Msg::Select(_) | Msg::Scope(_) | Msg::ChooseCommit(_) | Msg::Whitespace
                if self.listing =>
            {
                return false;
            }
            Msg::Select(source) => {
                if source == self.source
                    || (source.is_empty() && self.plain_root)
                    || (!source.is_empty() && !self.choices.iter().any(|r| r.source == source))
                {
                    return false;
                }
                self.source = source;
                self.mode.leave_checkout();
                self.remember();
                self.preview(ctx);
            }
            Msg::Scope(branch) => {
                if matches!(
                    (&self.mode, branch),
                    (Mode::Working, false) | (Mode::Branch, true)
                ) {
                    return false;
                }
                self.mode = if branch { Mode::Branch } else { Mode::Working };
                self.preview(ctx);
            }
            Msg::Commits => {
                if !self.can_list_commits(ctx.props())
                    || matches!(self.mode, Mode::Loading | Mode::Commits { .. })
                {
                    return false;
                }
                self.list_commits(ctx);
            }
            Msg::History(_, reply) => {
                self.mode = reply.as_ref().map_or(Mode::Failed, Mode::commits);
            }
            Msg::ChooseCommit(sha) => {
                if !self.mode.choose(&sha) {
                    return false;
                }
                self.preview(ctx);
            }
            Msg::Whitespace => {
                self.whitespace = !self.whitespace;
                self.preview(ctx);
            }
            Msg::Preview(_, response) => {
                self.working = false;
                match response {
                    Ok(items) if self.mode.accepts(self.cwd(ctx.props()), &items) => {
                        let checkout = self.cwd(ctx.props()).to_owned();
                        self.folds.load(&checkout, &items);
                        self.items = items;
                    }
                    Ok(_) => self.mode = Mode::Failed,
                    Err(_) if self.mode.viewing_commits() => self.mode = Mode::Failed,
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
            <div class="bar tabs" role="group" aria-label="변경 비교 범위">
                {for [(false,"작업 폴더"),(true,"브랜치 비교")].into_iter().map(|(branch,label)| {
                    let active = matches!((&self.mode,branch),(Mode::Working,false)|(Mode::Branch,true));
                    html!{<button class={classes!(active.then_some("selected"))}
                        aria-pressed={active.to_string()} disabled={self.listing}
                        onclick={link.callback(move |_|Msg::Scope(branch))}>{label}</button>}
                })}
                <button class={classes!(self.mode.viewing_commits().then_some("selected"))}
                    aria-pressed={self.mode.viewing_commits().to_string()}
                    disabled={!self.can_list_commits(ctx.props()) && !self.mode.viewing_commits()}
                    onclick={link.callback(|_|Msg::Commits)}>{"커밋"}</button>
            </div>
            {self.commit_control(ctx)}
            <div class="bar">
                <label><input disabled={self.listing} type="checkbox" checked={self.whitespace} onchange={link.callback(|_|Msg::Whitespace)}/>{"공백 제외"}</label>
                <button class="subtle" onclick={link.callback(|_|Msg::Refresh)}>{"새로고침"}</button>
            </div>
            if self.fallback {<small role="status">{"저장소 목록을 확인하지 못해 현재 작업 폴더를 표시합니다."}</small>}
            if self.working || self.listing { {busy()} }
            if rows(&self.items,"sources").iter().any(|source|source["truncated"]==true) {
                <small role="status">{"파일이 커서 변경 사항의 일부만 표시합니다."}</small>
            }
            <div class="scroll">
                {for rows(&self.items,"sources").iter().map(|source| self.diff(ctx,source))}
            </div>
        </div>}
    }
}

// Keep the response's exact line endings, including a final partial line
// from a truncated raw preview. Never infer HTML from a repository.
fn patch(text: &str) -> Html {
    html! {<pre class="diff">{for text.split_inclusive('\n').map(|line|{
        let class=if line.starts_with('+'){"addition"}else if line.starts_with('-'){"deletion"}else if line.starts_with("@@"){"hunk"}else{""};
        html!{<span {class}>{line}</span>}
    })}</pre>}
}
