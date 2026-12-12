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

struct Selection {
    target: Target,
    abort: AbortHandle,
    stage: Stage,
}

impl Drop for Selection {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

enum Stage {
    Loading,
    Failed,
    Ready(Preview, Option<String>),
}

pub(super) enum Command {
    Read(Box<Target>),
    Loaded(u64, Option<Preview>),
    Close,
    Edit,
    Change(String),
    Save,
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
            .is_some_and(|s| !current(&s.target, props, timeline))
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
        match command {
            Command::Read(target) => {
                if !current(&target, p, timeline)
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
                    abort,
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
                        let edit = json!({"type":"queued-run.edit","runId":row.target.run,"text":draft.take()?});
                        self.clear();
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
                    <button type="button" disabled={waiting||!can_save(preview,text)}
                        onclick={link.callback(|_|Action::Queue(Command::Save))}>{"수정 저장"}</button>
                }else{
                    <button type="button" disabled={waiting}
                        onclick={link.callback(|_|Action::Queue(Command::Edit))}>{"원문 수정"}</button>
                }
            </>},
          }}
          <button type="button" class="subtle" onclick={link.callback(|_|Action::Queue(Command::Close))}>{"원문 닫기"}</button>
        </section>}
    }

    pub fn editing(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| matches!(s.stage, Stage::Ready(_, Some(_))))
    }
}
