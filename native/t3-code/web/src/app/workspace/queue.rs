//! Owner-only, explicit, single-row lookup. Never merge the full response
//! into the timeline, a draft, browser storage or a share.
use super::*;
use crate::queue_detail::{Preview, Target};
use chat::{Action, Chat, Props};
use futures_util::future::{AbortHandle, Abortable};

#[derive(Default)]
pub(super) struct Reader {
    generation: u64,
    selected: Option<Selection>,
    region: NodeRef,
    editor: NodeRef,
    reveal: Option<Reveal>,
}

enum Reveal {
    Requested,
    Loaded,
}

#[derive(Clone, Copy, PartialEq)]
enum Save {
    Idle,
    Pending,
    Unconfirmed,
}

struct Selection {
    target: Target,
    save: Save,
    abort: Option<AbortHandle>,
    stage: Stage,
}

impl Drop for Selection {
    fn drop(&mut self) {
        if let Some(request) = self.abort.take() {
            request.abort();
        }
    }
}

enum Stage {
    Loading,
    Failed,
    Ready(Preview, Option<String>),
}

pub(super) enum Command {
    Read(Box<Target>),
    Open { target: Box<Target>, latest: bool },
    Loaded(u64, Option<Preview>),
    Close,
    Edit,
    Change(String),
    Save,
}

pub fn visible(p: &Props, timeline: &Timeline, run: &Value) -> Option<Target> {
    Target::for_visible(
        &p.session.auth,
        s(&p.config["environment"], "environmentId"),
        s(&p.project, "id"),
        &p.thread,
        timeline,
        run,
    )
}

// Only claim the original composer binding. A custom replacement on the
// same chord takes priority over the default; don't hijack unrelated keys.
fn edit_bound(config: &Value) -> bool {
    let Some(bindings) = config["keybindings"].as_array() else {
        return true;
    };
    bindings
        .iter()
        .rev()
        .find(|rule| {
            let k = &rule["shortcut"];
            k["key"] == "arrowup"
                && k["altKey"] == true
                && ["modKey", "ctrlKey", "shiftKey", "metaKey"]
                    .iter()
                    .all(|key| k[*key] != true)
        })
        .is_some_and(|rule| {
            let when = &rule["whenAst"];
            rule["command"] == "thread.editQueuedMessage"
                && (when.is_null()
                    || (when["type"] == "identifier" && when["name"] == "composerFocus"))
        })
}

fn current(target: &Target, p: &Props, timeline: &Timeline) -> bool {
    target.matches(
        &p.session.auth,
        s(&p.config["environment"], "environmentId"),
        s(&p.project, "id"),
        &p.thread,
        timeline,
    ) && answer::pending(&timeline.current).is_none()
}

fn can_save(preview: &Preview, text: &str) -> bool {
    text != preview.text
        && text.len() <= 1_048_576
        && (!text.trim().is_empty() || !preview.files.is_empty())
}

impl Reader {
    pub fn latest(&self, p: &Props, timeline: &Timeline) -> Option<Target> {
        if self.selected.is_some() {
            return None;
        }
        let run = crate::queue_detail::latest(&timeline.current)?;
        if !edit_bound(&p.config) {
            return None;
        }
        visible(p, timeline, run)
    }

    pub fn saving(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|row| row.save == Save::Pending)
    }

    // The original edit stays only on this selection, never in storage or
    // a separate retry buffer. Once retain() discards it, even the same
    // message ID reappearing cannot bring it back on a late reply.
    pub fn finish_save(&mut self, props: &Props, timeline: &Timeline, confirmed: bool) {
        self.retain(props, timeline);
        let Some(row) = self
            .selected
            .as_mut()
            .filter(|row| row.save == Save::Pending)
        else {
            return;
        };
        if confirmed {
            self.clear();
        } else {
            row.save = Save::Unconfirmed;
        }
    }

    pub fn clear(&mut self) {
        self.selected = None;
        self.reveal = None;
    }

    pub fn rendered(&mut self, following: bool) {
        match self.reveal.take() {
            None => return,
            // A delayed lookup may resize its inner row. It must never focus
            // the outer timeline after the owner has scrolled or clicked away.
            Some(Reveal::Loaded) => {
                if following {
                    self.keep_visible();
                }
                return;
            }
            Some(Reveal::Requested) => {}
        }
        let Some(region) = self.region.cast::<web_sys::HtmlElement>() else {
            return;
        };
        // A keyboard-opened row replaces its own lookup button. Keep Tab
        // inside the new panel instead of landing on the run's Start action.
        if let Some(field) = self.editor.cast::<HtmlTextAreaElement>() {
            let _ = field.focus();
        } else {
            let _ = region.focus();
        }
        self.keep_visible();
    }

    pub fn keep_visible(&self) {
        if let Some(region) = self.region.cast::<web_sys::HtmlElement>()
            && let Some(parent) = region.parent_element()
        {
            let box_rect = parent.get_bounding_client_rect();
            let row = region.get_bounding_client_rect();
            let delta = (row.top() - box_rect.top() - 3.)
                .min((row.bottom() - box_rect.bottom() + 3.).max(0.));
            parent.set_scroll_top(parent.scroll_top() + delta.round() as i32);
        }
    }

    pub fn retain(&mut self, props: &Props, timeline: &Timeline) {
        if self
            .selected
            .as_ref()
            .is_some_and(|s| !current(&s.target, props, timeline)
                || matches!(&s.stage, Stage::Ready(original,_) if !s.target.unchanged(&timeline.current,original)))
        {
            self.clear();
        }
    }

    pub fn update(
        &mut self,
        ctx: &Context<Chat>,
        timeline: &Timeline,
        command: Command,
    ) -> Option<Value> {
        let p = ctx.props();
        self.retain(p, timeline);
        if self.saving() {
            return None;
        }
        match command {
            Command::Open { target, latest } => {
                if self.editing()
                    || !current(&target, p, timeline)
                    || (latest && self.latest(p, timeline).as_ref() != Some(&target))
                {
                    return None;
                }
                let preview = target.extract(&timeline.current)?;
                let draft = preview.text.clone();
                self.reveal = Some(Reveal::Requested);
                self.selected = Some(Selection {
                    target: *target,
                    save: Save::Idle,
                    abort: None,
                    stage: Stage::Ready(preview, Some(draft)),
                });
            }
            Command::Read(target) => {
                if self.editing()
                    || !current(&target, p, timeline)
                    || self
                        .selected
                        .as_ref()
                        .is_some_and(|s| s.target == *target && matches!(s.stage, Stage::Loading))
                {
                    return None;
                }
                self.reveal = Some(Reveal::Requested);
                self.generation = self.generation.wrapping_add(1);
                let number = self.generation;
                let (abort, registration) = AbortHandle::new_pair();
                self.selected = Some(Selection {
                    target: (*target).clone(),
                    save: Save::Idle,
                    abort: Some(abort),
                    stage: Stage::Loading,
                });
                let api = p.session.bus.clone();
                ctx.link().send_future(async move {
                    let lookup = api.request(
                        "orchestration.getThreadProjection",
                        json!({"threadId":target.thread}),
                    );
                    let preview = Abortable::new(lookup, registration)
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .and_then(|data| target.extract(&data));
                    Action::Queue(Command::Loaded(number, preview))
                });
            }
            Command::Loaded(number, preview) => {
                if number == self.generation
                    && let Some(selection) = self.selected.as_mut()
                    && matches!(selection.stage, Stage::Loading)
                {
                    self.reveal.get_or_insert(Reveal::Loaded);
                    selection.stage = preview.map_or(Stage::Failed, |v| Stage::Ready(v, None));
                }
            }
            Command::Close => self.clear(),
            action => {
                let row = self.selected.as_mut()?;
                let Stage::Ready(preview, draft) = &mut row.stage else {
                    return None;
                };
                match action {
                    Command::Edit if draft.is_none() => {
                        self.reveal = Some(Reveal::Requested);
                        *draft = Some(preview.text.clone());
                    }
                    Command::Change(text) if draft.is_some() => *draft = Some(text),
                    Command::Save
                        if draft.as_deref().is_some_and(|text| can_save(preview, text)) =>
                    {
                        // Omitted attachments remain unchanged on this RPC.
                        let edit = json!({"type":"queued-run.edit","runId":row.target.run,"text":draft.as_deref()?});
                        if row.target.visible() {
                            row.save = Save::Pending;
                        } else {
                            self.clear();
                        }
                        return Some(edit);
                    }
                    _ => {}
                }
            }
        }
        None
    }

    pub fn missing(
        &self,
        ctx: &Context<Chat>,
        timeline: &Timeline,
        run: &Value,
        waiting: bool,
    ) -> Html {
        let p = ctx.props();
        let Some(target) = Target::for_missing(
            &p.session.auth,
            s(&p.config["environment"], "environmentId"),
            s(&p.project, "id"),
            &p.thread,
            timeline,
            run,
        ) else {
            return html! {<span class="cut">{"대기 메시지"}</span>};
        };
        let selected = self.selected.as_ref().filter(|v| v.target == target);
        let (label, busy) = match selected.map(|v| &v.stage) {
            Some(Stage::Loading) => ("확인 중…", true),
            Some(Stage::Failed) => ("다시 확인", false),
            Some(Stage::Ready(..)) => return html! {<span class="cut">{"선택한 메시지"}</span>},
            None => ("원문 확인", false),
        };
        html! {<button type="button" class="queue-read" disabled={waiting||busy}
        aria-busy={busy.to_string()}
        onclick={ctx.link().callback(move|_|Action::Queue(Command::Read(Box::new(target.clone()))))}>{label}</button>}
    }

    pub fn preview(&self, ctx: &Context<Chat>, run: &Value, waiting: bool) -> Html {
        let Some(selection) = self.selected.as_ref().filter(|v| run["id"] == v.target.run) else {
            return Html::default();
        };
        let link = ctx.link();
        html! {<section ref={self.region.clone()} class="queue-preview" aria-label="대기 메시지 원문" tabindex="-1" aria-live="polite">
          {match &selection.stage{
            Stage::Loading=>html!{<span role="status">{"원문을 불러오는 중…"}</span>},
            Stage::Failed=>html!{<span role="alert">{"원문과 첨부 정보를 확인하지 못했어요."}</span>},
            Stage::Ready(preview,draft)=>html!{<>
                if let Some(text)=draft{
                    <textarea ref={self.editor.clone()} aria-label="대기 메시지 수정" value={text.clone()} disabled={waiting}
                        onkeydown={link.batch_callback(|e:KeyboardEvent|{
                            if e.key()!="Escape" || keyboard::reserved(&e) || e.repeat() || e.alt_key()
                               || e.ctrl_key() || e.meta_key() || e.shift_key()
                               || e.target()!=document().active_element().map(Into::into) {return None;}
                            e.prevent_default(); e.stop_propagation();
                            Some(Action::Queue(Command::Close))
                        })}
                        oninput={link.callback(|e|Action::Queue(Command::Change(textarea(e))))}/>
                }else if !preview.text.is_empty(){
                    <p>{&preview.text}</p>
                }else{<p>{"첨부 파일만 있는 메시지"}</p>}
                if !preview.files.is_empty(){
                    <ul aria-label="대기 메시지 첨부">
                    {for preview.files.iter().map(|(name,size)|html!{<li>{format!("{name} · {size} B")}</li>})}
                    </ul>
                }
                if let Some(text)=draft{
                    if selection.save==Save::Unconfirmed {
                        <p role="alert">{"저장 여부를 확인하지 못했어요. 대기열 원문을 확인한 뒤 필요하면 다시 저장하세요."}</p>
                    }
                    <button type="button" aria-busy={self.saving().to_string()} disabled={waiting||!can_save(preview,text)}
                        onkeydown={Callback::from(|e:KeyboardEvent|{
                            if matches!(e.key().as_str(),"Enter"|" ") &&
                                (keyboard::reserved(&e)||e.repeat()||e.alt_key()||e.ctrl_key()||e.meta_key()||e.shift_key()){
                                e.prevent_default();
                            }
                        })}
                        onclick={link.callback(|_|Action::Queue(Command::Save))}>{"수정 저장"}</button>
                }else{
                    <button type="button" disabled={waiting}
                        onclick={link.callback(|_|Action::Queue(Command::Edit))}>{"원문 수정"}</button>
                }
            </>},
          }}
          <button type="button" class="subtle" disabled={self.saving()} onclick={link.callback(|_|Action::Queue(Command::Close))}>{if self.editing(){"수정 취소"}else{"원문 닫기"}}</button>
        </section>}
    }

    pub fn editing(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| matches!(s.stage, Stage::Ready(_, Some(_))))
    }
}
