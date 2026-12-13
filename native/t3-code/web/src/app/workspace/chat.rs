use super::*;
use crate::prompt_history::{Direction, History, Step};
use crate::suggestion::{Decision, Suggestions};
use prompt::{Draft, Edit};
use std::{cell::RefCell, rc::Rc};
use web_sys::HtmlElement;

// The Home owns this for one connected workspace; a keyed Chat remount on
// thread navigation must not resurrect a suggestion dismissed with Escape.
pub(super) type Dismissals = Rc<RefCell<Suggestions>>;

#[derive(Clone, PartialEq)]
pub(super) struct Hint {
    run: String,
    pub text: String,
}

#[derive(Properties, Clone, PartialEq)]
pub(super) struct Props {
    pub session: Session,
    pub send_shortcut: crate::shortcut::SendShortcut,
    pub thread: String,
    pub project: Value,
    pub config: Value,
    pub summary: Value,
    pub suggestions: Dismissals,
    pub recovery: prompt::Recovery,
    pub onpick: Callback<(String, String)>,
    pub onstar: Callback<(String, String, String)>,
    pub error: Callback<String>,
}
struct PendingRecall {
    field: HtmlTextAreaElement,
    caret: u32,
    _ime: EventListener,
}

pub(super) struct Chat {
    _subscription: Option<Subscription>,
    timeline: Timeline,
    draft: Draft,
    stash: stash::Drawer,
    waiting: bool,
    resume_refresh: Option<(i64, Timeout)>,
    queued: queue::Reader,
    dictating: bool,
    viewport: NodeRef,
    _queue_resize: EventListener,
    follow: bool,
    history: bool,
    recall: History,
    pending_recall: Option<PendingRecall>,
    offset: Option<i32>,
    key: String,
    show_guest: bool,
    invite: Option<(String, String)>,
    suggestion: Option<Subscription>,
    hint: Option<Hint>,
}
pub(super) enum Action {
    Event(Reply),
    Dictating(bool),
    Edit(Edit),
    Send,
    Sent(Reply),
    Upload(Vec<web_sys::File>),
    Uploaded(Result<Vec<Value>, String>),
    Command(Value),
    Queue(queue::Command),
    QueueSaved(bool),
    ResumeQueue,
    Resumed(Reply),
    ResumeRefreshTimeout(i64),
    Direct(&'static str, Value),
    Reply(Reply),
    Follow,
    QueueResize,
    History,
    Recall(Direction, HtmlTextAreaElement),
    CancelRecall,
    Stash(stash::Command),
    Picker(picker::Command),
    Earlier(String, Reply),
    Guest,
    CreateInvite,
    Invite(Reply),
    Suggestion(Reply),
    ChooseHint(Hint, Decision),
}
impl Chat {
    fn sync_suggestions(&mut self, ctx: &Context<Self>) {
        let p = ctx.props();
        if p.config["settings"]["promptSuggestionsEnabled"] != true
            || !p.session.operate()
            || p.thread.is_empty()
            || !p.summary["latestRunId"].is_string()
        {
            self.suggestion = None;
            self.hint = None;
        } else if self.suggestion.is_none() {
            self.suggestion = p.session.bus.subscribe(
                "orchestration.subscribePromptSuggestion",
                json!({"threadId":p.thread}),
                ctx.link().callback(Action::Suggestion),
            );
        }
    }

    fn offered_hint(&self, p: &Props) -> Option<&Hint> {
        let hint = self.hint.as_ref()?;
        let projection = &self.timeline.current;
        if self.waiting
            || self.dictating
            || self.stash.open
            || self.draft.picker.open()
            || !self.draft.can_suggest(projection)
            || answer::pending(projection).is_some()
            || self.suggestion.is_none()
        {
            return None;
        }
        let run = p
            .suggestions
            .borrow()
            .offered_run(&p.thread, &p.summary, projection)?;
        (hint.run == run).then_some(hint)
    }

    fn resume_control(&self, p: &Props) -> prompt::Resume {
        let projection = &self.timeline.current;
        if !p.session.operate()
            || !self.draft.text.trim().is_empty()
            || !self.draft.files.is_empty()
            || self.draft.uploading
            || self.stash.open
            || self.draft.picker.open()
            || answer::pending(projection).is_some()
            || self.queued.editing()
            || !queue_resume::available(projection, &p.thread)
        {
            prompt::Resume::Hidden
        } else if self.waiting || self.dictating || self.resume_refresh.is_some() {
            prompt::Resume::Busy
        } else {
            prompt::Resume::Ready
        }
    }

    fn act(&mut self, ctx: &Context<Self>, input: Value) {
        let props = ctx.props();
        if !props.session.operate() || props.thread.is_empty() || self.waiting {
            return;
        }
        let save = input["type"] == "queued-run.edit" && self.queued.saving();
        if !save {
            self.queued.clear();
        }
        self.draft.picker.cancel();
        self.waiting = true;
        let api = props.session.bus.clone();
        let target = props.thread.clone();
        ctx.link().send_future(async move {
            let result = api.command(&target, input).await;
            if save {
                Action::QueueSaved(result.is_ok())
            } else {
                Action::Reply(result)
            }
        });
    }
    fn can_open_queue_edit(&self) -> bool {
        !self.waiting
            && !self.dictating
            && !self.draft.uploading
            && self.resume_refresh.is_none()
            && !self.stash.open
            && !self.draft.picker.open()
    }

    fn can_recall(&self, p: &Props) -> bool {
        !self.waiting
            && !self.dictating
            && !self.stash.open
            && !self.draft.picker.open()
            && !self.draft.uploading
            && self.draft.files.is_empty()
            && p.session.operate()
            && self.timeline.current["thread"]["id"] == p.thread
            && !self.timeline.current["thread"]["archivedAt"].is_string()
            && answer::pending(&self.timeline.current).is_none()
            && self.recall.eligible(&p.thread, &self.draft.text)
            && (self.timeline.cursor.is_some() || self.timeline.items().next().is_some())
    }

    fn navigate(
        &mut self,
        ctx: &Context<Self>,
        direction: Direction,
        field: HtmlTextAreaElement,
        load: bool,
    ) -> bool {
        let props = ctx.props();
        if !self.can_recall(props)
            || field.value() != self.draft.text
            || !field.matches(":focus").unwrap_or(false)
        {
            return false;
        }
        if direction == Direction::Forward {
            self.pending_recall = None;
        } else if self.pending_recall.is_some() {
            return false;
        }
        match self.recall.step(
            direction,
            &props.thread,
            &self.draft.text,
            self.timeline.visible_rows(),
        ) {
            Step::Replace(text) => {
                self.draft.edit(Edit::Text(text), props);
                self.draft.store(&self.key);
                true
            }
            Step::Earlier if load && !self.history && self.timeline.cursor.is_some() => {
                let Some(caret) = field.selection_start().ok().flatten() else {
                    return false;
                };
                let link = ctx.link().clone();
                let ime = EventListener::new(&field, "compositionstart", move |_| {
                    link.send_message(Action::CancelRecall)
                });
                self.pending_recall = Some(PendingRecall {
                    field,
                    caret,
                    _ime: ime,
                });
                self.earlier(ctx);
                true
            }
            _ => false,
        }
    }

    fn earlier(&mut self, ctx: &Context<Self>) {
        if self.history {
            return;
        }
        let Some(cursor) = self.timeline.cursor.clone() else {
            return;
        };
        self.history = true;
        let thread =
            url::form_urlencoded::byte_serialize(ctx.props().thread.as_bytes()).collect::<String>();
        let endpoint = query(
            &format!("/api/orchestration/threads/{thread}/history"),
            &[("cursor", &cursor)],
        );
        ctx.link()
            .send_future(async move { Action::Earlier(cursor, get(&endpoint).await) });
    }
    fn guest(&self, ctx: &Context<Self>) -> Html {
        let share = &self.timeline.current["thread"]["guestShare"];
        let link = ctx.link();
        let admin = ctx.props().session.permits("access:write");
        let count = rows(share, "messages")
            .iter()
            .filter(|m| m["status"] == "pending")
            .count();
        let can_create = admin && ctx.props().config["settings"]["guestSharingEnabled"] == true;
        if !share.is_object() && !can_create {
            return Html::default();
        }
        let close = link.batch_callback(|_| {
            window()
                .confirm_with_message("초대를 취소하고 모든 게스트 접속을 종료할까요?")
                .unwrap_or(false)
                .then(|| Action::Command(json!({"type":"thread.guest-share.close"})))
        });
        html! {<div class="guest-controls">
            <button class="subtle" onclick={link.callback(|_|Action::Guest)}>
                {if count>0{format!("검토할 제안 {count}개")}else if share.is_object(){"게스트 공유 관리".into()}else{"게스트 초대".into()}}
            </button>
            if self.show_guest{
                <section class="review">
                    if let Some(name)=share["guestName"].as_str(){<strong>{format!("{name} · 게스트")}</strong>}
                    if share.is_object(){<small>{format!("{} 만료",time(s(share,"expiresAt")))}</small>}
                    if can_create{
                        if let Some((key,value))=&self.invite&&share["id"]==*key&&share["guestName"].is_null(){
                            <button onclick={{let value=value.clone(); Callback::from(move|_|{let _=window().navigator().clipboard().write_text(&value);})}}>{"초대 링크 복사"}</button>
                        }
                        if count==0{
                            <button disabled={self.waiting} onclick={link.callback(|_|Action::CreateInvite)}>
                                {if share.is_object(){"링크 교체"}else{"24시간 초대 링크 만들기"}}
                            </button>
                        }
                    }
                    if share.is_object()&&ctx.props().session.operate(){<button onclick={close}>{"공유 종료"}</button>}
                    {for rows(share,"messages").iter().filter(|m|m["status"]=="pending").map(|m|{
                        let key=m["id"].clone();
                        let send=json!({"type":"message.dispatch","guestMessageId":key,"messageId":id(),"text":"","createdBy":"user","creationSource":"web","attachments":[],
                            "dispatchMode":{"type":"queue_after_active"}});
                        html!{<div class="review-row">
                            <div class="prompt">{s(m,"text")}</div>
                            {for rows(m,"attachments").iter().map(|f|thread::attachment(f,""))}
                            <div class="bar">
                                <button disabled={self.waiting} onclick={link.callback(move|_|Action::Command(send.clone()))}>{"승인하고 전송"}</button>
                                <button disabled={self.waiting} onclick={link.callback(move|_|Action::Command(json!({"type":"thread.guest-message.dismiss","guestMessageId":key})))}>{"거절"}</button>
                            </div>
                        </div>}
                    })}
                </section>
            }
        </div>}
    }
}
impl Component for Chat {
    type Properties = Props;
    type Message = Action;
    fn create(ctx: &Context<Self>) -> Self {
        let p = ctx.props();
        let key = format!(
            "t3/draft/v2/{}",
            json!([
                p.session.auth["sessionId"],
                p.config["environment"]["environmentId"],
                p.project["id"],
                p.thread
            ])
        );
        let draft = Draft::load(&key, p);
        let subscription = (!p.thread.is_empty())
            .then(|| {
                p.session.bus.subscribe(
                    "orchestration.subscribeThread",
                    json!({"threadId":p.thread,"acceptBoundedSnapshot":true}),
                    ctx.link().callback(Action::Event),
                )
            })
            .flatten();
        Self {
            _subscription: subscription,
            timeline: Timeline::default(),
            draft,
            stash: stash::Drawer::new(ctx),
            waiting: false,
            resume_refresh: None,
            queued: queue::Reader::default(),
            dictating: false,
            viewport: NodeRef::default(),
            _queue_resize: {
                let link = ctx.link().clone();
                EventListener::new(&window(), "resize", move |_| {
                    link.send_message(Action::QueueResize)
                })
            },
            follow: true,
            offset: None,
            history: false,
            recall: History::default(),
            pending_recall: None,
            key,
            show_guest: false,
            invite: None,
            suggestion: None,
            hint: None,
        }
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Props) -> bool {
        if old.session.bus != ctx.props().session.bus {
            self.queued.clear();
        }
        if old.config != ctx.props().config {
            crate::model_preferences::reconcile(
                &ctx.props().config,
                Some(&old.config),
                &mut self.draft.selection,
            );
            self.draft
                .picker
                .reconcile(&ctx.props().config, &self.draft.runtime);
        }
        self.queued.retain(ctx.props(), &self.timeline);
        self.sync_suggestions(ctx);
        true
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Action) -> bool {
        let props = ctx.props();
        let link = ctx.link();
        match msg {
            Action::Event(Ok(snapshot)) => {
                let prev = &self.timeline.current["thread"];
                let thread = &snapshot["projection"]["thread"];
                let share = &thread["guestShare"];
                if share["guestName"].is_string()
                    || self
                        .invite
                        .as_ref()
                        .is_some_and(|(id, _)| share["id"] != *id)
                {
                    self.invite = None;
                }
                if prev["modelSelection"] != thread["modelSelection"] {
                    self.draft.picker.cancel();
                    self.draft.selection = thread["modelSelection"].clone();
                    crate::model_preferences::reconcile(
                        &props.config,
                        None,
                        &mut self.draft.selection,
                    );
                }
                if prev["runtimeMode"] != thread["runtimeMode"] {
                    self.draft.picker.cancel();
                    self.draft.runtime = s(thread, "runtimeMode").to_owned();
                }
                self.draft.plan = thread["interactionMode"] == "plan";
                self.timeline.snapshot(&snapshot);
                self.queued.retain(props, &self.timeline);
                if self
                    .resume_refresh
                    .as_ref()
                    .is_some_and(|(revision, _)| self.timeline.sequence >= Some(*revision))
                {
                    self.resume_refresh = None;
                }
                if answer::pending(&self.timeline.current).is_some()
                    || self.timeline.current["thread"]["archivedAt"].is_string()
                {
                    self.stash.cancel();
                    self.draft.picker.cancel();
                }
                self.sync_suggestions(ctx);
            }
            Action::Suggestion(reply) => {
                self.hint = reply.ok().and_then(|v| {
                    let run = s(&v, "runId");
                    let text = s(&v, "text");
                    (!run.is_empty() && !text.trim().is_empty()).then(|| Hint {
                        run: run.into(),
                        text: text.into(),
                    })
                });
            }
            Action::Picker(command) => {
                if !props.session.operate()
                    || self.waiting
                    || self.dictating
                    || answer::pending(&self.timeline.current).is_some()
                    || self.timeline.current["thread"]["archivedAt"].is_string()
                {
                    self.draft.picker.cancel();
                    return true;
                }
                self.pending_recall = None;
                self.stash.cancel();
                if self.draft.picker.update(
                    ctx,
                    command,
                    &mut self.draft.selection,
                    &self.draft.runtime,
                ) {
                    self.draft.store(&self.key);
                }
            }
            Action::Stash(command) => {
                if !matches!(command, stash::Command::Refresh) {
                    self.draft.picker.cancel();
                }
                if !props.session.operate()
                    || self.waiting
                    || self.dictating
                    || answer::pending(&self.timeline.current).is_some()
                    || self.timeline.current["thread"]["archivedAt"].is_string()
                {
                    self.stash.cancel();
                    return false;
                }
                self.pending_recall = None;
                match self.stash.update(ctx, &mut self.draft, &self.key, command) {
                    Ok(true) => self.recall.reset(),
                    Ok(false) => {}
                    Err(message) => props.error.emit(message.into()),
                }
            }
            Action::ChooseHint(hint, decision) => {
                self.stash.cancel();
                self.draft.picker.cancel();
                self.pending_recall = None;
                // A late key event may race a draft edit or a newer run.
                if self.offered_hint(props) != Some(&hint) {
                    return false;
                }
                match decision {
                    Decision::Accept => {
                        self.draft.edit(Edit::Text(hint.text), props);
                        self.draft.store(&self.key);
                    }
                    Decision::Dismiss => props
                        .suggestions
                        .borrow_mut()
                        .dismiss(&props.thread, &hint.run),
                }
            }
            Action::Event(Err(msg)) => {
                self.queued.clear();
                props.error.emit(msg);
            }
            Action::Dictating(value) => {
                self.stash.cancel();
                self.draft.picker.cancel();
                self.pending_recall = None;
                self.dictating = value;
            }
            Action::Edit(edit) => {
                self.stash.cancel();
                self.draft.picker.cancel();
                self.pending_recall = None;
                if matches!(edit, Edit::Text(_)) {
                    self.recall.reset();
                }
                let update = self.draft.edit(edit, props);
                self.draft.store(&self.key);
                if let Some(command) = update {
                    self.act(ctx, command);
                }
            }
            Action::Upload(files) => {
                if self.draft.uploading || self.waiting || !props.session.operate() {
                    return false;
                }
                if files.len() + self.draft.files.len() > 32 {
                    props.error.emit("첨부는 32개까지 가능합니다.".into());
                    return false;
                }
                self.pending_recall = None;
                self.recall.reset();
                self.stash.cancel();
                self.draft.picker.cancel();
                self.draft.uploading = true;
                let api = props.session.bus.clone();
                link.send_future(
                    async move { Action::Uploaded(prompt::upload(&api, files).await) },
                );
            }
            Action::Uploaded(files) => {
                self.draft.uploading = false;
                match files {
                    Ok(files) => {
                        self.draft.files.extend(files);
                        self.draft.store(&self.key);
                    }
                    Err(e) => props.error.emit(e),
                }
            }
            Action::Send => {
                if self.waiting
                    || self.dictating
                    || self.queued.editing()
                    || !props.session.operate()
                    || !self.draft.ready()
                {
                    return false;
                }
                self.waiting = true;
                self.queued.clear();
                self.pending_recall = None;
                self.recall.reset();
                self.stash.cancel();
                self.draft.picker.cancel();
                self.follow = true;
                let (op, request) = self.draft.request(props, &self.timeline.current);
                let api = props.session.bus.clone();
                link.send_future(async move { Action::Sent(api.request(op, request).await) });
            }
            Action::Sent(reply) => {
                self.waiting = false;
                match reply {
                    Ok(value) => {
                        self.draft.clear();
                        self.draft.store(&self.key);
                        self.hint = None;
                        if let Some(key) = value["threadId"].as_str() {
                            props
                                .onpick
                                .emit((s(&props.project, "id").into(), key.to_owned()));
                        }
                    }
                    Err(msg) => props.error.emit(msg),
                }
            }
            Action::Queue(command) => {
                if (self.waiting || self.resume_refresh.is_some())
                    && !matches!(command, queue::Command::Close | queue::Command::Loaded(..))
                {
                    return false;
                }
                if matches!(command, queue::Command::Open { .. }) && !self.can_open_queue_edit() {
                    return false;
                }
                let cancelled = self.queued.editing() && matches!(command, queue::Command::Close);
                if let Some(edit) = self.queued.update(ctx, &self.timeline, command) {
                    self.act(ctx, edit);
                } else if cancelled
                    && let Some(field) = self.stash.field.cast::<HtmlTextAreaElement>()
                {
                    let _ = field.focus();
                }
            }
            Action::QueueSaved(confirmed) => {
                self.waiting = false;
                self.queued.finish_save(props, &self.timeline, confirmed);
            }
            Action::ResumeQueue => {
                // Only a fresh activation of the explicit button may release
                // the whole queue. Empty composer submits never enter here.
                if self.resume_control(props) != prompt::Resume::Ready {
                    return false;
                }
                self.queued.clear();
                self.waiting = true;
                let api = props.session.bus.clone();
                let thread = props.thread.clone();
                link.send_future(async move {
                    Action::Resumed(api.command(&thread, json!({"type":"queue.resume"})).await)
                });
            }
            Action::Resumed(reply) => {
                self.waiting = false;
                match reply {
                    Err(msg) => props.error.emit(msg),
                    Ok(value) => {
                        // Commit acknowledgement can precede the projection.
                        // Debounce the old button, not the draft. Never retry a
                        // write on timeout or silently lock a stale subscription.
                        let revision = value["sequence"].as_i64().unwrap_or_else(|| {
                            self.timeline.sequence.unwrap_or_default().saturating_add(1)
                        });
                        if self.timeline.sequence < Some(revision) {
                            let expired =
                                link.callback(move |_| Action::ResumeRefreshTimeout(revision));
                            self.resume_refresh =
                                Some((revision, Timeout::new(8_000, move || expired.emit(()))));
                        }
                    }
                }
            }
            Action::ResumeRefreshTimeout(revision) => {
                if self
                    .resume_refresh
                    .as_ref()
                    .is_none_or(|(r, _)| *r != revision)
                {
                    return false;
                }
                self.resume_refresh = None;
                props.error.emit(
                    "재개 후 대기열을 확인하지 못했어요. 다시 시도하기 전에 대화를 새로고침하세요."
                        .into(),
                );
            }
            Action::Command(value) => self.act(ctx, value),
            Action::Direct(method, input) => {
                if self.waiting {
                    return false;
                }
                self.waiting = true;
                let api = props.session.bus.clone();
                link.send_future(async move { Action::Reply(api.request(method, input).await) });
            }
            Action::Reply(value) => {
                self.waiting = false;
                if let Err(msg) = value {
                    props.error.emit(msg);
                }
            }
            Action::History => self.earlier(ctx),
            Action::Recall(direction, field) => return self.navigate(ctx, direction, field, true),
            Action::CancelRecall => {
                self.pending_recall = None;
                return false;
            }
            Action::Earlier(cursor, result) => {
                self.history = false;
                self.follow = false;
                self.offset = self
                    .viewport
                    .cast::<HtmlElement>()
                    .map(|v| v.scroll_height() - v.scroll_top());
                match result {
                    Ok(data) => {
                        let current = self.timeline.cursor.as_deref() == Some(&cursor);
                        self.timeline.prepend(&cursor, data);
                        // One page per press. Loading history must not replace a newer edit,
                        // a moved cursor, or the draft of a different (remounted) chat.
                        if current
                            && let Some(request) = self.pending_recall.take()
                            && request.field.selection_start().ok().flatten() == Some(request.caret)
                            && prompt::at_edge(&request.field, Direction::Backward)
                        {
                            self.navigate(ctx, Direction::Backward, request.field, false);
                        }
                    }
                    Err(msg) => props.error.emit(msg),
                }
                self.pending_recall = None;
            }
            Action::QueueResize => {
                // A shorter viewport must not put the previously pinned queue
                // behind the composer, or pull a reader out of older messages.
                if self.follow
                    && self.offset.is_none()
                    && let Some(viewport) = self.viewport.cast::<HtmlElement>()
                    && matches!(viewport.query_selector(".queue"), Ok(Some(_)))
                {
                    self.queued.keep_visible();
                    viewport.set_scroll_top(viewport.scroll_height());
                }
                return false;
            }
            Action::Follow => {
                if let Some(v) = self.viewport.cast::<HtmlElement>() {
                    self.follow = v.scroll_height() - v.scroll_top() - v.client_height() < 60;
                }
                return false;
            }
            Action::Guest => {
                self.show_guest = !self.show_guest;
                if !self.show_guest {
                    self.invite = None;
                }
            }
            Action::CreateInvite => {
                if !window().confirm_with_message("게스트에게 이전 대화와 새 답변, 도구 실행 내역과 첨부파일을 공유할까요? 기존 초대는 취소됩니다.").unwrap_or(false){return false;}
                let api = props.session.bus.clone();
                let data = json!({"threadId":props.thread});
                self.waiting = true;
                link.send_future(async move {
                    Action::Invite(api.request("guestShare.create", data).await)
                });
            }
            Action::Invite(result) => {
                self.waiting = false;
                match result {
                    Ok(value) => {
                        self.invite =
                            Some((s(&value["share"], "id").into(), s(&value, "url").into()))
                    }
                    Err(e) => props.error.emit(e),
                }
            }
        }
        true
    }
    fn rendered(&mut self, _: &Context<Self>, _: bool) {
        self.queued.rendered(self.follow);
        self.stash.rendered();
        self.draft.picker.rendered(&self.stash.field);
        if let Some(v) = self.viewport.cast::<HtmlElement>() {
            if let Some(offset) = self.offset.take() {
                v.set_scroll_top(v.scroll_height() - offset);
            } else if self.follow {
                v.set_scroll_top(v.scroll_height());
            }
        }
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let props = ctx.props();
        let link = ctx.link();
        let p = &self.timeline.current;
        let t = &p["thread"];
        let new = props.thread.is_empty();
        let archived = t["archivedAt"].is_string();
        let operable = props.session.operate();
        let pending = answer::pending(p);
        let can_open_edit = self.can_open_queue_edit();
        if !new && t.is_null() {
            return html! {<div class="conversation loading">{busy()}</div>};
        }
        html! {<div class="conversation">
            <ContextProvider<asset::Thread> context={asset::Thread(props.thread.clone())}>
            <div class="timeline" ref={self.viewport.clone()} onscroll={link.callback(|_|Action::Follow)}>
                <div class="column">
                    if self.timeline.cursor.is_some(){
                        <button class="subtle earlier" disabled={self.history} onclick={link.callback(|_|Action::History)}>{"이전 대화 불러오기"}</button>
                    }
                    if new||rows(p,"visibleTurnItems").is_empty(){
                        <div class="welcome"><span class="logo">{"</>"}</span>
                            <h1>{s(&props.project,"title")}</h1>
                            <p>{if operable{"무엇을 도와드릴까요?"}else{"읽을 대화를 선택하세요."}}</p>
                        </div>
                    }
                    {for self.timeline.items().filter(|v|{
                        let run=record(p,"runs",s(v,"runId"));
                        !(v["inputIntent"]=="queued_turn"&&run["completedAt"].is_null())
                    }).map(|item|{
                        let run=record(p,"runs",s(item,"runId"));
                        html!{<thread::Row key={s(item,"id").to_string()} data={item.clone()} speak={operable} status={s(run,"status").to_string()}/>}
                    })}
                    if !archived && operable && pending.is_none(){
                        {prompt::queue(ctx,&self.timeline,&self.queued,self.waiting||self.resume_refresh.is_some(),can_open_edit)}
                    }
                </div>
            </div>
            </ContextProvider<asset::Thread>>
            <div class="compose-wrap">
                <div class="column">
                    if archived{
                        <div class="bar">{"보관된 대화"}
                            if operable{<button onclick={link.callback(|_|Action::Command(json!({"type":"thread.unarchive"})))}>{"보관함에서 꺼내기"}</button>}
                        </div>
                    }else if operable{
                        if let Some(item)=pending{
                            <answer::RequestCard key={s(item,"id").to_owned()} item={item.clone()} thread={props.thread.clone()}
                              waiting={self.waiting} action={link.callback(|v|v)}/>
                        }else{
                            if props.recovery.pending(&self.key) {
                                <small role="status" class="unsaved-draft">
                                    {if self.draft.text.is_empty() && self.draft.files.is_empty(){
                                        "저장된 초안을 지우지 못했어요. 새로고침하면 이전 글이 다시 보일 수 있어요."
                                    }else{
                                        "브라우저에 초안을 저장하지 못했어요. 새로고침하거나 연결·환경을 바꾸기 전에 내용을 복사하세요."
                                    }}
                                </small>
                            }
                            {self.stash.view(ctx,self.waiting||self.dictating||self.draft.uploading)}
                            {self.draft.picker.view(ctx,&self.draft.selection)}
                            {self.draft.view(ctx,p,prompt::Controls{
                                waiting:self.waiting||self.dictating, hint:self.offered_hint(props),
                                can_recall:self.can_recall(props), resume:self.resume_control(props),
                                editing:self.queued.editing(),
                                latest_edit:if can_open_edit{self.queued.latest(props,&self.timeline)}else{None},
                            },&self.stash)}
                        }
                        if !new{ {self.guest(ctx)} }
                    }
                </div>
            </div>
        </div>}
    }
}
