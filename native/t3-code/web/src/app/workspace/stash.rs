//! Owner composer only. Keep uploads as host-owned references, never data URLs.
use super::*;
use crate::{
    prompt_stash::{self, Plan},
    stash_store::{Book, Entry},
};
use chat::{Action, Chat};
use prompt::Draft;
use web_sys::{Element, Storage};

const STORAGE: &str = "보관함을 저장할 수 없습니다. 브라우저의 사이트 저장 공간을 확인하세요.";
const CHANGED: &str = "보관함이 변경되었습니다. 다시 선택하세요.";
const EXPIRED: &str =
    "첨부 파일을 확인할 수 없어 복원하지 않았습니다. 보관한 메시지는 남아 있습니다.";

pub(super) enum Command {
    Save,
    Toggle,
    Close,
    Dismiss,
    Move(bool),
    Select(usize),
    Restore(String),
    Delete(String),
    Verified(String, Entry, bool),
    Refresh,
}

#[derive(Clone)]
pub(super) struct Keys {
    open: bool,
    selected: Option<String>,
}

impl Keys {
    // Only dispatch from the focused composer, its badge and its drawer. A
    // file editor, terminal, modifier chord or IME owns its own key sequence.
    pub fn handle(&self, e: &KeyboardEvent) -> Option<Action> {
        if keyboard::reserved(e) {
            return None;
        }
        let target = e.target_dyn_into::<Element>()?;
        if !target.matches(":focus").unwrap_or(false) {
            return None;
        }
        let editor = target.is_instance_of::<HtmlTextAreaElement>();
        let modified = e.ctrl_key() || e.meta_key();
        // A focused button would synthesize a click even if we simply
        // ignored modified Enter. Keep ordinary Enter on Delete/Close native.
        if self.open
            && e.key() == "Enter"
            && (modified || e.shift_key() || e.alt_key())
            && target.has_attribute("data-stash-restore")
        {
            e.prevent_default();
            return None;
        }
        if e.shift_key() || e.alt_key() {
            return None;
        }
        let command = match e.key().as_str() {
            "s" | "S" if editor && (e.ctrl_key() ^ e.meta_key()) => Command::Save,
            _ if !self.open => return None,
            "Escape" if !modified => Command::Close,
            "ArrowDown" | "ArrowUp" if !modified && self.selected.is_some() => {
                Command::Move(e.key() == "ArrowDown")
            }
            "Backspace" if modified => Command::Delete(self.selected.clone()?),
            // Delete and close are real buttons: do not steal native Enter.
            "Enter"
                if !modified
                    && (editor
                        || target.has_attribute("data-stash-badge")
                        || target.has_attribute("data-stash-restore")) =>
            {
                self.selected
                    .clone()
                    .map_or(Command::Close, Command::Restore)
            }
            _ => return None,
        };
        e.prevent_default();
        e.stop_propagation();
        (!e.repeat()).then_some(Action::Stash(command))
    }
}

pub(super) struct Drawer {
    pub field: NodeRef,
    pub open: bool,
    book: Book,
    index: usize,
    verifying: Option<String>,
    focus: bool,
    scroll: bool,
    _changes: EventListener,
    outside: Option<EventListener>,
}

impl Drawer {
    pub fn new(ctx: &Context<Chat>) -> Self {
        let p = ctx.props();
        let book = Book::new(
            s(&p.session.auth, "sessionId"),
            s(&p.config["environment"], "environmentId"),
        );
        let link = ctx.link().clone();
        let changes = EventListener::new(&window(), "storage", move |_| {
            link.send_message(Action::Stash(Command::Refresh))
        });
        let mut drawer = Self {
            field: NodeRef::default(),
            book,
            open: false,
            index: 0,
            focus: false,
            scroll: false,
            verifying: None,
            _changes: changes,
            outside: None,
        };
        let _ = drawer.read();
        drawer
    }

    pub fn keys(&self) -> Keys {
        Keys {
            open: self.open,
            selected: self.book.entries.get(self.index).map(|e| e.id.clone()),
        }
    }

    pub fn cancel(&mut self) {
        self.open = false;
        self.outside = None;
        self.verifying = None;
    }

    fn toggle(&mut self, ctx: &Context<Chat>) {
        if self.open {
            self.cancel();
            return;
        }
        self.open = true;
        self.index = 0;
        let link = ctx.link().clone();
        self.outside = Some(EventListener::new(&document(), "pointerdown", move |e| {
            if e.target_dyn_into::<Element>()
                .and_then(|el| el.closest(".prompt-stash").ok().flatten())
                .is_none()
            {
                link.send_message(Action::Stash(Command::Dismiss));
            }
        }));
    }

    // Re-read before each write: another tab may have stashed or consumed
    // an entry. Reject malformed/foreign records instead of replacing them.
    fn read(&mut self) -> Result<(Storage, String), &'static str> {
        let key = self.book.key().ok_or(STORAGE)?;
        let store = window().local_storage().ok().flatten().ok_or(STORAGE)?;
        let raw = store.get_item(&key).map_err(|_| STORAGE)?;
        if let Some(raw) = raw {
            self.book = self.book.decode(&raw).ok_or(STORAGE)?;
        } else {
            self.book.entries.clear();
        }
        self.index = self.index.min(self.book.entries.len().saturating_sub(1));
        Ok((store, key))
    }

    fn write(&mut self, store: &Storage, key: &str, book: Book) -> Result<(), &'static str> {
        if book.entries.is_empty() {
            store.remove_item(key).map_err(|_| STORAGE)?;
        } else {
            let raw = serde_json::to_string(&book).map_err(|_| STORAGE)?;
            if book.decode(&raw).is_none() {
                return Err(STORAGE);
            }
            store.set_item(key, &raw).map_err(|_| STORAGE)?;
        }
        self.index = self.index.min(book.entries.len().saturating_sub(1));
        self.book = book;
        Ok(())
    }

    pub fn update(
        &mut self,
        ctx: &Context<Chat>,
        draft: &mut Draft,
        draft_key: &str,
        command: Command,
    ) -> Result<bool, &'static str> {
        match command {
            Command::Refresh => {
                if self.read().is_err() {
                    self.book.entries.clear();
                    self.cancel();
                }
                return Ok(false);
            }
            Command::Dismiss | Command::Close => {
                self.focus = matches!(command, Command::Close);
                self.cancel();
                return Ok(false);
            }
            Command::Move(next) => {
                let n = self.book.entries.len();
                if n > 0 {
                    self.index = if next {
                        (self.index + 1) % n
                    } else {
                        (self.index + n - 1) % n
                    };
                    self.scroll = true;
                }
                return Ok(false);
            }
            Command::Select(i) => {
                self.index = i;
                return Ok(false);
            }
            Command::Verified(ref ticket, _, _) if self.verifying.as_ref() != Some(ticket) => {
                return Ok(false);
            }
            Command::Verified(..) => self.verifying = None,
            _ if self.verifying.is_some() => return Ok(false),
            _ => {}
        }
        if draft.uploading {
            return Err("파일 업로드가 끝난 뒤 다시 보관하세요.");
        }
        // Yew input events can lag the actual field. Never take or overwrite
        // a different draft, especially following an asynchronous file check.
        if !self
            .field
            .cast::<HtmlTextAreaElement>()
            .is_some_and(|f| f.value() == draft.text)
        {
            return Ok(false);
        }
        let (store, key) = self.read()?;
        let mut book = self.book.clone();
        let mut verified = false;
        let id = match command {
            Command::Save => {
                match prompt_stash::plan(&draft.text, draft.files.len(), book.entries.len())? {
                    Plan::Save(text) => {
                        book.entries.insert(
                            0,
                            Entry {
                                id: id(),
                                text: text.into(),
                                files: draft.files.clone(),
                            },
                        );
                        // Persist first. A failed write must leave the editor intact.
                        self.write(&store, &key, book)?;
                        draft.text.clear();
                        draft.files.clear();
                        draft.store(draft_key);
                        self.cancel();
                        self.focus = true;
                        return Ok(true);
                    }
                    Plan::RestoreOne => book.entries[0].id.clone(),
                    Plan::Toggle => {
                        self.toggle(ctx);
                        return Ok(false);
                    }
                }
            }
            Command::Toggle => {
                self.toggle(ctx);
                return Ok(false);
            }
            Command::Restore(id) => id,
            Command::Verified(_, entry, valid) => {
                if !valid {
                    return Err(EXPIRED);
                }
                if !book.entries.contains(&entry) {
                    return Err(CHANGED);
                }
                verified = true;
                entry.id
            }
            Command::Delete(id) => {
                let i = book
                    .entries
                    .iter()
                    .position(|e| e.id == id)
                    .ok_or(CHANGED)?;
                book.entries.remove(i);
                self.write(&store, &key, book)?;
                if self.book.entries.is_empty() {
                    self.cancel();
                    self.focus = true;
                }
                return Ok(false);
            }
            _ => return Ok(false),
        };
        let i = book
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(CHANGED)?;
        let entry = book.entries.remove(i);
        if !verified && !entry.files.is_empty() {
            let ticket = super::id();
            self.verifying = Some(ticket.clone());
            let bus = ctx.props().session.bus.clone();
            ctx.link().send_future(async move {
                let ready = verify_uploads(&bus, &entry.files).await;
                Action::Stash(Command::Verified(ticket, entry, ready))
            });
            return Ok(false);
        }
        let (text, files) =
            prompt_stash::merged(&draft.text, &draft.files, &entry.text, &entry.files)?;
        // Commit to the per-tab draft before removing the saved copy. Keeping
        // both temporarily is safer than losing data on quota errors.
        draft
            .persist(draft_key, &text, &files)
            .map_err(|_| STORAGE)?;
        if let Err(error) = self.write(&store, &key, book) {
            draft.store(draft_key);
            return Err(error);
        }
        draft.text = text;
        draft.files = files;
        self.cancel();
        self.focus = true;
        Ok(true)
    }

    pub fn rendered(&mut self) {
        if std::mem::take(&mut self.focus)
            && let Some(field) = self.field.cast::<HtmlTextAreaElement>()
        {
            let _ = field.focus();
            let end = field.value().encode_utf16().count() as u32;
            let _ = field.set_selection_range(end, end);
        }
        if std::mem::take(&mut self.scroll)
            && let Ok(Some(row)) = document().query_selector(".prompt-stash [aria-current=true]")
        {
            row.scroll_into_view_with_bool(false);
        }
    }

    pub fn view(&self, ctx: &Context<Chat>, busy: bool) -> Html {
        let count = self.book.entries.len();
        if count == 0 && !self.open {
            return Html::default();
        }
        let link = ctx.link();
        let disabled = busy || self.verifying.is_some();
        let keys = self.keys();
        let onkeydown = link.batch_callback(move |e| keys.handle(&e));
        html! {<div class="prompt-stash" {onkeydown}>
            <button type="button" class="stash-badge" data-stash-badge="true"
                aria-label={format!("보관한 메시지 {count}개 열기")} aria-expanded={self.open.to_string()}
                disabled={disabled} onclick={link.callback(|_|Action::Stash(Command::Toggle))}>
                <svg aria-hidden="true" width="13" height="15" viewBox="0 0 14 16"><path d="M2 2h10v12L7 11l-5 3Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>
                {"보관함"}<strong>{count}</strong>
            </button>
            if self.verifying.is_some(){<small role="status">{"첨부 확인 중"}</small>}
            if self.open {
                <section class="stash-panel" aria-label="보관한 메시지">
                    <div class="bar"><strong>{"보관함"}</strong><small>{"↑ ↓ 선택 · Enter 복원"}</small>
                        <button type="button" class="subtle" aria-label="보관함 닫기" onclick={link.callback(|_|Action::Stash(Command::Close))}>{"×"}</button>
                    </div>
                    if count==0 {<p>{"아직 보관한 메시지가 없습니다. 입력 후 ⌘ / Ctrl + S로 보관하세요."}</p>}
                    <ul>{for self.book.entries.iter().enumerate().map(|(i,entry)|{
                        let restore=entry.id.clone();
                        let delete=entry.id.clone();
                        let snippet=if entry.text.is_empty() {"첨부 파일".into()} else {entry.text.trim().chars().take(100).collect::<String>()};
                        html!{<li key={entry.id.clone()} aria-current={(self.index==i).to_string()}
                            onmouseenter={link.callback(move|_|Action::Stash(Command::Select(i)))}
                            onfocusin={link.callback(move|_|Action::Stash(Command::Select(i)))}>
                            <button type="button" class="subtle" data-stash-restore="true" disabled={disabled}
                                aria-label={format!("보관 메시지 복원: {snippet}")} onclick={link.callback(move |_| Action::Stash(Command::Restore(restore.clone())))}>
                                <span class="cut">{snippet}</span>
                                if !entry.files.is_empty(){<small>{format!("첨부 {}",entry.files.len())}</small>}
                            </button>
                            <button type="button" class="subtle" aria-label="보관 메시지 삭제" disabled={disabled}
                                onclick={link.callback(move |_| Action::Stash(Command::Delete(delete.clone())))}>{"삭제"}</button>
                        </li>}
                    })}</ul>
                </section>
            }
        </div>}
    }
}

async fn verify_uploads(bus: &Bus, files: &[Value]) -> bool {
    for file in files {
        // Mint a grant to check that the host can still open this upload.
        // Do not follow, download or persist the short-lived URL.
        let input = json!({"resource":{"_tag":"attachment","attachmentId":file["id"]}});
        if !bus
            .request("assets.createUrl", input)
            .await
            .is_ok_and(|v| s(&v, "relativeUrl").starts_with("/api/assets/"))
        {
            return false;
        }
    }
    true
}
