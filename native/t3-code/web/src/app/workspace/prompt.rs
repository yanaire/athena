use super::*;
use crate::managed_ui::Policy;
use crate::prompt_history::Direction;
use crate::suggestion::Decision;
use chat::{Action, Chat, Hint, Props};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use web_sys::{File, FileList};

/// Overlay only failed sessionStorage writes inside one mounted Home.
/// Replacing the authenticated view, permissions or environment drops it.
/// No stale draft may take precedence over a newer edit or deliberate clear.
#[derive(Clone, Default)]
pub(super) struct Recovery(Rc<RefCell<HashMap<String, Value>>>);
impl PartialEq for Recovery {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Recovery {
    pub fn pending(&self, key: &str) -> bool {
        self.0.borrow().contains_key(key)
    }
    fn get(&self, key: &str) -> Option<Value> {
        self.0.borrow().get(key).cloned()
    }
    fn remember(&self, key: &str, data: Value) {
        self.0.borrow_mut().insert(key.to_owned(), data);
    }
    fn saved(&self, key: &str) {
        self.0.borrow_mut().remove(key);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Resume {
    Hidden,
    Ready,
    Busy,
}

pub(super) struct Controls<'a> {
    pub waiting: bool,
    pub hint: Option<&'a Hint>,
    pub can_recall: bool,
    pub resume: Resume,
    pub editing: bool,
    pub latest_edit: Option<crate::queue_detail::Target>,
}

pub(super) struct Draft {
    recovery: Recovery,
    pub(super) text: String,
    pub files: Vec<Value>,
    pub uploading: bool,
    pub selection: Value,
    pub picker: picker::Picker,
    pub runtime: String,
    pub plan: bool,
    worktree: bool,
    fresh: bool,
    delivery: String,
}
pub(super) enum Edit {
    Text(String),
    Remove(usize),
    Mode(String),
    Plan,
    Fresh,
    Worktree,
    Delivery(String),
}
fn provider<'a>(config: &'a Value, key: &Value) -> &'a Value {
    rows(config, "providers")
        .iter()
        .find(|v| v["instanceId"] == *key)
        .unwrap_or(&Value::Null)
}
fn model(p: &Value) -> Value {
    json!({"instanceId":p["instanceId"],"model":p["models"][0]["slug"]})
}
fn files(list: Option<FileList>) -> Vec<File> {
    let Some(list) = list else {
        return vec![];
    };
    (0..list.length())
        .filter_map(|index| list.item(index))
        .collect()
}
async fn one(api: &Bus, file: File) -> Reply {
    let name = file.name();
    let mime = file.type_();
    let image = matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    );
    let limit = if image { 10 } else { 50 };
    if file.size() < 1. || file.size() > f64::from(limit * 1024 * 1024) {
        return Err(format!("파일 크기를 확인하세요. 최대 {limit} MB입니다."));
    }
    let mut record = json!({"name":name,"sizeBytes":file.size() as u64,"type":if image{"image"}else{"file"},
        "mimeType":if mime.is_empty(){"application/octet-stream"}else{&mime}});
    let url = api
        .request("attachments.createUploadUrl", record.clone())
        .await?;
    let path = s(&url, "relativeUrl");
    if !path.starts_with("/api/attachments/upload/") {
        return Err("첨부 주소가 올바르지 않습니다.".into());
    }
    let result = Request::post(path)
        .body(file)
        .map_err(network)?
        .send()
        .await
        .map_err(network)?;
    if !result.ok() {
        return Err("파일을 업로드하지 못했습니다.".into());
    }
    record["id"] = url["attachmentId"].clone();
    Ok(record)
}
pub(super) async fn upload(api: &Bus, files: Vec<File>) -> Result<Vec<Value>, String> {
    let mut records = Vec::<Value>::new();
    for file in files {
        match one(api, file).await {
            Ok(record) => records.push(record),
            Err(e) => {
                for other in &records {
                    let _ = api
                        .request("attachments.delete", json!({"attachmentId":other["id"]}))
                        .await;
                }
                return Err(e);
            }
        }
    }
    Ok(records)
}
// Textarea offsets count UTF-16 units. Measure the prefix with the browser's
// own wrapping and font metrics in a hidden, non-interactive sibling. Never
// change the real editor's selection, scroll offset, focus or undo stack.
pub(super) fn at_edge(field: &HtmlTextAreaElement, direction: Direction) -> bool {
    let Some(start) = field.selection_start().ok().flatten() else {
        return false;
    };
    if field.selection_end().ok().flatten() != Some(start) {
        return false;
    }
    let value = field.value();
    let caret = start as usize;
    if value.is_empty()
        || (direction == Direction::Backward && caret == 0)
        || (direction == Direction::Forward && caret == value.encode_utf16().count())
    {
        return true;
    }
    let prefix = value.encode_utf16().take(caret).collect::<Vec<_>>();
    let Ok(prefix) = String::from_utf16(&prefix) else {
        return false;
    };
    if (direction == Direction::Backward && prefix.contains('\n'))
        || (direction == Direction::Forward && value[prefix.len()..].contains('\n'))
    {
        return false;
    }
    let Some(parent) = field.parent_element() else {
        return false;
    };
    let Some(probe) = document()
        .create_element("textarea")
        .ok()
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        return false;
    };
    let style = format!(
        "position:absolute;visibility:hidden;overflow:hidden;height:0;min-height:0;width:{}px",
        field.client_width()
    );
    if probe.set_attribute("style", &style).is_err() || parent.append_child(&probe).is_err() {
        return false;
    }
    probe.set_value(if direction == Direction::Backward {
        "x"
    } else {
        &value
    });
    let target_height = probe.scroll_height();
    probe.set_value(&prefix);
    let matches = target_height > 0 && probe.scroll_height() == target_height;
    probe.remove();
    matches
}

impl Draft {
    pub fn load(key: &str, p: &Props) -> Self {
        let candidates = rows(&p.config, "providers");
        let first = candidates
            .iter()
            .find(|v| {
                v["enabled"] == true && v["installed"] == true && !rows(v, "models").is_empty()
            })
            .or_else(|| candidates.first())
            .unwrap_or(&Value::Null);
        let stored = p
            .recovery
            .get(key)
            .or_else(|| {
                window()
                    .session_storage()
                    .ok()
                    .flatten()
                    .and_then(|v| v.get_item(key).ok().flatten())
                    .and_then(|v| serde_json::from_str::<Value>(&v).ok())
            })
            .unwrap_or_default();
        let mut selection = if stored["selection"]["model"].is_string() {
            stored["selection"].clone()
        } else if p.project["defaultModelSelection"]["model"].is_string() {
            p.project["defaultModelSelection"].clone()
        } else {
            model(first)
        };
        crate::model_preferences::reconcile(&p.config, None, &mut selection);
        let runtime = p.config["settings"]["defaultRuntimeMode"]
            .as_str()
            .unwrap_or("approval-required");
        Self {
            recovery: p.recovery.clone(),
            text: s(&stored, "text").into(),
            files: rows(&stored, "files").to_vec(),
            uploading: false,
            selection,
            picker: picker::Picker::default(),
            plan: stored["plan"] == true,
            runtime: runtime.into(),
            worktree: p.project["defaultThreadEnvMode"] == "worktree",
            fresh: false,
            delivery: "queue_after_active".into(),
        }
    }
    fn snapshot(&self, text: &str, files: &[Value]) -> Value {
        if files.is_empty() && text.is_empty() {
            Value::Null
        } else {
            json!({"text":text,"files":files,"selection":self.selection,"plan":self.plan})
        }
    }

    fn save(&self, key: &str, data: &Value) -> Result<(), JsValue> {
        let store = window().session_storage()?.ok_or(JsValue::NULL)?;
        if data.is_null() {
            store.remove_item(key)?;
        } else {
            store.set_item(key, &data.to_string())?;
        }
        self.recovery.saved(key);
        Ok(())
    }

    pub fn store(&self, key: &str) {
        let data = self.snapshot(&self.text, &self.files);
        if self.save(key, &data).is_err() {
            self.recovery.remember(key, data);
        }
    }

    // Taking a stash requires a durable write. Keep its original copy on
    // failure; the proposed text is not an applied edit at that point.
    pub fn persist(&self, key: &str, text: &str, files: &[Value]) -> Result<(), JsValue> {
        self.save(key, &self.snapshot(text, files))
    }
    pub fn edit(&mut self, edit: Edit, p: &Props) -> Option<Value> {
        let mut change = None;
        match edit {
            Edit::Text(value) => self.text = value,
            Edit::Remove(n) if n < self.files.len() => {
                let file = self.files.remove(n);
                let api = p.session.bus.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = api
                        .request("attachments.delete", json!({"attachmentId":file["id"]}))
                        .await;
                });
            }
            Edit::Remove(_) => {}
            Edit::Mode(value) => {
                if Policy::from_config(&p.config).mode_denied(&value) {
                    return None;
                }
                if value=="full-access"&&!window().confirm_with_message("전체 접근은 별도의 확인 없이 파일과 명령을 사용할 수 있습니다. 계속할까요?").unwrap_or(false){return None;}
                self.runtime = value;
                change = Some(json!({"type":"thread.runtime-mode.set","runtimeMode":self.runtime}));
            }
            Edit::Plan => {
                self.plan = !self.plan;
                change = Some(
                    json!({"type":"thread.interaction-mode.set","interactionMode":if self.plan{"plan"}else{"default"}}),
                );
            }
            Edit::Fresh => self.fresh = !self.fresh,
            Edit::Worktree => self.worktree = !self.worktree,
            Edit::Delivery(value) => self.delivery = value,
        }
        if p.thread.is_empty() { None } else { change }
    }
    pub fn clear(&mut self) {
        self.text.clear();
        self.files.clear();
        self.fresh = false;
        self.delivery = "queue_after_active".into();
    }
    pub fn needs_modifier(&self, props: &Props) -> bool {
        props.send_shortcut.requires_modifier(&self.text)
    }
    pub fn ready(&self) -> bool {
        !self.uploading
            && (!self.text.trim().is_empty() || !self.files.is_empty())
            && self.selection["model"].is_string()
    }
    pub fn request(&self, p: &Props, projection: &Value) -> (&'static str, Value) {
        let message = id();
        let command = id();
        let text = self.text.trim();
        if p.thread.is_empty() {
            let title = text
                .lines()
                .next()
                .filter(|t| !t.is_empty())
                .unwrap_or("새 대화")
                .chars()
                .take(72)
                .collect::<String>();
            return (
                "orchestration.launchThread",
                json!({
                    "commandId":command,"threadId":id(),"projectId":p.project["id"],"creationSource":"web",
                    "modelSelection":self.selection,"title":title,"generateTitle":true,"runtimeMode":self.runtime,
                    "interactionMode":if self.plan{"plan"}else{"default"},
                    "workspaceStrategy":{"type":if self.worktree{"worktree"}else{"root"}},
                    "initialMessage":{"messageId":message,"text":text,"attachments":self.files},
                }),
            );
        }
        let active = running(projection);
        let mode = match (self.delivery.as_str(), active) {
            ("defer_start", _) => json!({"type":"defer_start"}),
            ("steer_active" | "restart_active", Some(run)) => {
                json!({"type":self.delivery,"targetRunId":run["id"]})
            }
            (_, Some(_)) => json!({"type":"queue_after_active"}),
            _ => json!({"type":"start_immediately"}),
        };
        (
            "orchestration.dispatchCommand",
            json!({"type":"message.dispatch","threadId":p.thread,"commandId":command,
            "createdBy":"user","creationSource":"web","attachments":self.files,"text":text,"messageId":message,
            "dispatchMode":mode,"modelSelection":self.selection,"freshContext":self.fresh}),
        )
    }
    pub fn can_suggest(&self, projection: &Value) -> bool {
        !self.uploading
            && self.text.is_empty()
            && self.files.is_empty()
            && running(projection).is_none()
    }

    pub fn view(
        &self,
        ctx: &Context<Chat>,
        projection: &Value,
        controls: Controls<'_>,
        stash: &stash::Drawer,
    ) -> Html {
        let Controls {
            waiting,
            hint,
            can_recall,
            resume,
            editing,
            latest_edit,
        } = controls;
        let edit_hint = latest_edit.is_some().then_some("Alt+ArrowUp");
        let link = ctx.link();
        let p = ctx.props();
        let new = p.thread.is_empty();
        let key = &self.selection["instanceId"];
        let current = provider(&p.config, key);
        let policy = Policy::from_config(&p.config);
        let run = running(projection);
        let can_steer = current["driver"] == "codex" && !self.fresh;
        let shortcut = if self.needs_modifier(p) {
            "⌘ / Ctrl + Enter 전송"
        } else {
            "Enter 전송 · Shift + Enter 줄바꿈"
        };
        let label = if self.delivery == "defer_start" {
            "보류"
        } else if run.is_none() {
            "전송"
        } else if self.delivery == "steer_active" {
            "추가 지시"
        } else if self.delivery == "restart_active" {
            "재시작"
        } else {
            "대기열에 추가"
        };
        let onsubmit = link.callback(|e: SubmitEvent| {
            e.prevent_default();
            Action::Send
        });
        let placeholder = hint.map_or_else(
            || "무엇을 도와드릴까요?".to_owned(),
            |hint| format!("{}  ⇥ Tab · →", hint.text),
        );
        let ghost = hint.cloned();
        let needs_modifier = self.needs_modifier(p);
        let draft_at_render = can_recall.then(|| self.text.clone());
        let keys = stash.keys();
        let model_keys = picker::Keys::new(&p.config);
        let keydown = link.batch_callback(move |e: KeyboardEvent| {
            if let Some(action) = model_keys.toggle(&e).or_else(|| keys.handle(&e)) {
                return Some(action);
            }
            if !editing && keyboard::send(&e, needs_modifier) {
                return Some(Action::Send);
            }
            let field = e.target_dyn_into::<HtmlTextAreaElement>()?;
            if e.alt_key()
                && e.key() == "ArrowUp"
                && !keyboard::reserved(&e)
                && !e.ctrl_key()
                && !e.shift_key()
                && !e.meta_key()
                && !e.get_modifier_state("AltGraph")
                && field.matches(":focus").unwrap_or(false)
                && field.selection_start().ok().flatten() == Some(0)
                && field.selection_end().ok().flatten() == Some(0)
            {
                let target = latest_edit.as_ref()?;
                e.prevent_default();
                e.stop_propagation();
                return (!e.repeat()).then(|| {
                    Action::Queue(queue::Command::Open {
                        target: Box::new(target.clone()),
                        latest: true,
                    })
                });
            }
            if keyboard::reserved(&e)
                || e.repeat()
                || e.shift_key()
                || e.meta_key()
                || e.ctrl_key()
                || e.alt_key()
                || !field.matches(":focus").unwrap_or(false)
            {
                return None;
            }
            // Prevent default synchronously, before Yew schedules its update.
            // A pending browser edit can be newer than the rendered draft.
            let action = match e.key().as_str() {
                "ArrowUp" | "ArrowDown" => {
                    let direction = if e.key() == "ArrowUp" {
                        Direction::Backward
                    } else {
                        Direction::Forward
                    };
                    if field.value() != *draft_at_render.as_ref()? || !at_edge(&field, direction) {
                        return None;
                    }
                    Action::Recall(direction, field)
                }
                "Tab" | "ArrowRight" | "Escape" if field.value().is_empty() => {
                    let decision = if e.key() == "Escape" {
                        Decision::Dismiss
                    } else {
                        Decision::Accept
                    };
                    Action::ChooseHint(ghost.as_ref()?.clone(), decision)
                }
                _ => return None,
            };
            e.prevent_default();
            e.stop_propagation();
            Some(action)
        });
        let choose = link.callback(|e: Event| {
            let target = e.target_unchecked_into::<HtmlInputElement>();
            let chosen = files(target.files());
            target.set_value("");
            Action::Upload(chosen)
        });
        let mimes = link.batch_callback(|e: Event| {
            let chosen = files(
                e.dyn_ref::<web_sys::ClipboardEvent>()?
                    .clipboard_data()
                    .and_then(|d| d.files()),
            );
            if chosen.is_empty() {
                return None;
            }
            e.prevent_default();
            Some(Action::Upload(chosen))
        });
        html! {<form class="compose owner" {onsubmit}
            ondragover={Callback::from(|e:DragEvent|e.prevent_default())}
            ondrop={link.callback(|e:DragEvent|{e.prevent_default();Action::Upload(files(e.data_transfer().and_then(|d|d.files())))})}>
            if !self.files.is_empty(){
                <div class="attachments">
                    {for self.files.iter().enumerate().map(|(n,file)|html!{
                        <button class="file" type="button" disabled={waiting} onclick={link.callback(move|_|Action::Edit(Edit::Remove(n)))}>
                            {format!("{}  ×",s(file,"name"))}
                        </button>
                    })}
                </div>
            }
            <textarea ref={stash.field.clone()} value={self.text.clone()} aria-label="메시지" aria-keyshortcuts={edit_hint} disabled={waiting}
                {placeholder}
                oninput={link.callback(|e|Action::Edit(Edit::Text(textarea(e))))}
                onblur={link.callback(|_|Action::CancelRecall)} onkeydown={keydown} onpaste={mimes}/>
            <div class="bar options">
                <label class="button file-add" for="attachments" title="파일 첨부">
                    <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-linecap="round" stroke-width="1.8" aria-hidden="true">
                        <path d="M20 11 11 20a6 6 0 0 1-8.5-8.5l9-9a4 4 0 0 1 5.7 5.7l-9 9a2 2 0 0 1-2.8-2.8L14 6"/>
                    </svg>
                </label>
                <input id="attachments" class="hidden" type="file" aria-label="파일 첨부" multiple=true onchange={choose} disabled={waiting||self.uploading}/>
                <button type="button" class={classes!("subtle",self.plan.then_some("selected"))} disabled={waiting}
                    aria-pressed={self.plan.to_string()} onclick={link.callback(|_|Action::Edit(Edit::Plan))}>{"계획"}</button>
                <details class="extras">
                    <summary aria-label="전송 옵션">{"•••"}</summary>
                    <div class="option-card">
                        <small class="branch-info">{format!("브랜치 · {}",projection["thread"]["branch"].as_str().unwrap_or("로컬"))}</small>
                        <button type="button" disabled={waiting||self.uploading}
                            title="⌘ / Ctrl + S" onclick={link.callback(|e:MouseEvent| {
                                if let Some(details)=e.target_dyn_into::<web_sys::Element>().and_then(|el|el.closest("details").ok().flatten()){
                                    let _=details.remove_attribute("open");
                                }
                                Action::Stash(stash::Command::Save)
                            })}>{"메시지 보관 / 복원"}</button>
                        <label>{"권한"}
                            <select aria-label="권한" aria-describedby={policy.ceiling().map(|_|"runtime-ceiling")} onchange={link.callback(|e|Action::Edit(Edit::Mode(select(e))))} disabled={waiting}>
                                {for [("approval-required","승인 필요"),("auto-accept-edits","편집 자동 승인"),("auto","자동"),("full-access","전체 접근")]
                                    .into_iter().filter(|(k,_)|rows(current,"supportedRuntimeModes").iter().any(|m|m==k))
                                    .map(|(k,label)|html!{<option value={k} disabled={policy.mode_denied(k)} selected={self.runtime==k}>{label}</option>})}
                            </select>
                        </label>
                        if let Some(reason)=policy.ceiling(){<small id="runtime-ceiling">{reason}</small>}
                        if new{
                            <label><input type="checkbox" checked={self.worktree} onchange={link.callback(|_|Action::Edit(Edit::Worktree))}/>{"새 워크트리 사용"}</label>
                        }else{
                            <label>{"실행 방식"}
                                <select aria-label="실행 방식" onchange={link.callback(|e|Action::Edit(Edit::Delivery(select(e))))}>
                                    <option value="queue_after_active" selected={self.delivery=="queue_after_active"}>{"순서대로 실행"}</option>
                                    <option value="defer_start" selected={self.delivery=="defer_start"}>{"실행 보류"}</option>
                                    if run.is_some(){
                                        if can_steer{<option value="steer_active" selected={self.delivery=="steer_active"}>{"현재 작업에 추가 지시"}</option>}
                                        <option value="restart_active" selected={self.delivery=="restart_active"}>{"현재 작업 중지 후 시작"}</option>
                                    }
                                </select>
                            </label>
                            <label><input type="checkbox" checked={self.fresh} onchange={link.callback(|_|Action::Edit(Edit::Fresh))}/>{"새 컨텍스트로 시작"}</label>
                        }
                        <small class="send-hint">{shortcut}</small>
                    </div>
                </details>
                {self.picker.trigger(ctx,current,&self.selection,waiting,model_keys)}
                <voice::Mic disabled={waiting} draft={self.text.clone()} busy={link.callback(Action::Dictating)}
                    edit={link.callback(|text|Action::Edit(Edit::Text(text)))}/>
                if waiting||self.uploading{ {busy()} }
                if run.is_some(){<button class="stop failed" type="button" onclick={link.callback(|_|Action::Command(json!({"type":"thread.stop"})))}>{"중지"}</button>}
                if resume != Resume::Hidden {
                    <button key="queue-resume" class="primary send-arrow" type="button"
                        aria-label="보류한 대기열 전체 재개" title="보류한 대기열 전체 재개"
                        disabled={resume==Resume::Busy} aria-busy={(resume==Resume::Busy).to_string()}
                        onkeydown={Callback::from(|e:KeyboardEvent|{
                            if matches!(e.key().as_str(),"Enter"|" ") && (keyboard::reserved(&e) || e.repeat()) {
                                e.prevent_default();
                            }
                        })}
                        onclick={link.callback(|_|Action::ResumeQueue)}>
                        <svg viewBox="0 0 24 24" width="17" height="17" fill="currentColor" aria-hidden="true">
                            <path d="M7 4v16l13-8z"/>
                        </svg>
                    </button>
                }else{
                <button class={classes!("primary",(label=="전송").then_some("send-arrow"))} type="submit"
                    aria-label={label} title={if label=="전송"{shortcut}else{label}} disabled={!self.ready()||waiting||editing}>
                    if label=="전송"{
                        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2" aria-hidden="true">
                            <path d="M12 19V5m-6 6 6-6 6 6"/>
                        </svg>
                    }else{{label}}
                </button>
                }
            </div>
        </form>}
    }
}
fn running(projection: &Value) -> Option<&Value> {
    rows(projection, "runs")
        .iter()
        .find(|r| r["completedAt"].is_null() && r["status"] != "queued" && r["queueHeld"] != true)
}
pub(super) fn queue(
    ctx: &Context<Chat>,
    timeline: &Timeline,
    reader: &queue::Reader,
    waiting: bool,
    can_open_edit: bool,
) -> Html {
    let p = &timeline.current;
    let link = ctx.link();
    let queue = rows(p, "runs")
        .iter()
        .filter(|r| queue_resume::queued(r))
        .collect::<Vec<_>>();
    if queue.is_empty() {
        return Html::default();
    }
    let held = queue.iter().filter(|r| r["queueHeld"] == true).count();
    let blocked = waiting || reader.editing();
    html! {<div class="queue">
        if held>0 {
            <div class="queue-status" role="status">{format!("대기열 {}개 · {}개 보류 중",queue.len(),held)}</div>
        }
        {for queue.into_iter().map(|r|{
            let msg=record(p,"messages",s(r,"userMessageId"));
            let run=r["id"].clone();
            let act=|label:&'static str,kind:&'static str|{
                let data=json!({"type":kind,"runId":run});
                html!{<button class="subtle" disabled={blocked} onclick={link.callback(move|_|Action::Command(data.clone()))}>{label}</button>}
            };
            let text=s(msg,"text").to_owned();
            html!{<><div class="bar">
                <span class={classes!("tag",(r["queueHeld"]==true).then_some("pending"))}>{if r["queueHeld"]==true{"보류"}else{"대기"}}</span>
                if msg.is_null(){
                    {reader.missing(ctx,timeline,r,blocked)}
                }else{
                    <span class="cut">{text}</span>
                }
                if let Some(target)=queue::visible(ctx.props(),timeline,r){
                    <button type="button" class="subtle" disabled={blocked||!can_open_edit}
                        onclick={link.callback(move|_|Action::Queue(queue::Command::Open{
                            target:Box::new(target.clone()),latest:false
                        }))}>{"수정"}</button>
                }
                {act("시작","queued-run.start")} {act("취소","queued-run.cancel")}
            </div>
            {reader.preview(ctx,r,waiting)}
            </>}
        })}
    </div>}
}
