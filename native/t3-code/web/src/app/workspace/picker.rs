//! A local-only model browser. Browsing an instance has no effect on the
//! outgoing draft; confirmation chooses both identifiers in a single step.
use super::*;
use crate::model_picker::Catalog;
use chat::{Action, Chat};
use web_sys::{Element, HtmlElement};

#[derive(Default)]
pub(super) struct Picker {
    popup: Option<Popup>,
    focus: Option<Focus>,
    scroll: bool,
}

struct Popup {
    catalog: Catalog,
    group: usize,
    query: String,
    found: Vec<usize>,
    cursor: usize,
    _outside: [EventListener; 2],
}

#[derive(Clone, Copy)]
pub(super) enum Focus {
    Composer,
    Search,
    Panel,
    Provider(usize),
}

pub(super) enum Command {
    Toggle(bool),
    Close(bool),
    Filter(String),
    Group(usize, bool),
    Cycle(bool),
    Move(bool),
    Focus(Focus),
    Pick(usize),
}

// These chords ship in the v0.1.15 keybindings. Don't reclaim one after a
// custom rule has replaced it; the complete keybinding editor is separate.
#[derive(Clone, Copy)]
pub(super) struct Keys {
    toggle: bool,
    previous: bool,
    next: bool,
}
impl Keys {
    pub fn new(config: &Value) -> Self {
        let bound = |key: &str, command: &str| {
            let Some(rules) = config["keybindings"].as_array() else {
                return true;
            };
            rules
                .iter()
                .rev()
                .find(|rule| {
                    let chord = &rule["shortcut"];
                    chord["modKey"] == true
                        && chord["shiftKey"] == true
                        && chord["ctrlKey"] != true
                        && chord["metaKey"] != true
                        && chord["altKey"] != true
                        && chord["key"] == key
                })
                .is_some_and(|rule| rule["command"] == command)
        };
        Self {
            toggle: bound("m", "modelPicker.toggle"),
            previous: bound("arrowup", "modelPicker.previousProvider"),
            next: bound("arrowdown", "modelPicker.nextProvider"),
        }
    }

    pub fn toggle(self, e: &KeyboardEvent) -> Option<Action> {
        if !self.toggle
            || keyboard::reserved(e)
            || !chord(e)
            || !(e.key().eq_ignore_ascii_case("m") || e.code() == "KeyM")
            || !e
                .target_dyn_into::<Element>()?
                .matches(":focus")
                .unwrap_or(false)
        {
            return None;
        }
        intercept(e, Command::Toggle(false))
    }
}

fn chord(e: &KeyboardEvent) -> bool {
    (e.ctrl_key() ^ e.meta_key()) && e.shift_key() && !e.alt_key()
}

fn intercept(e: &KeyboardEvent, command: Command) -> Option<Action> {
    e.prevent_default();
    e.stop_propagation();
    (!e.repeat()).then_some(Action::Picker(command))
}

fn neighbor(at: usize, count: usize, down: bool) -> usize {
    if count == 0 {
        return 0;
    }
    (at + if down { 1 } else { count - 1 }) % count
}

impl Popup {
    fn show_group(&mut self, group: usize, selection: &Value) {
        self.query.clear();
        self.group = group;
        self.found = self.catalog.results(group, "");
        self.cursor = self
            .found
            .iter()
            .position(|&i| {
                self.catalog.providers[group].id == selection["instanceId"]
                    && self.catalog.models[i].slug == selection["model"]
            })
            .unwrap_or(0);
    }

    fn keyboard(&self, keys: Keys) -> impl Fn(KeyboardEvent) -> Option<Action> + 'static {
        let selected = self.found.get(self.cursor).copied();
        let group = self.group;
        let count = self.catalog.providers.len();
        let browsing = self.query.is_empty() && count > 0;
        let rendered_query = self.query.clone();
        move |e| {
            // The search lives outside the send form. Let even the final
            // Safari 229 / IME Escape or Enter complete without a click.
            e.stop_propagation();
            if keyboard::reserved(&e) {
                return None;
            }
            let target = e.target_dyn_into::<Element>()?;
            if !target.matches(":focus").unwrap_or(false) {
                return None;
            }
            if chord(&e) {
                return match e.key().as_str() {
                    "ArrowDown" if keys.next => intercept(&e, Command::Cycle(true)),
                    "ArrowUp" if keys.previous => intercept(&e, Command::Cycle(false)),
                    _ => keys.toggle(&e),
                };
            }
            if e.alt_key() || e.ctrl_key() || e.meta_key() {
                return None;
            }
            let provider = target
                .get_attribute("data-provider-index")
                .and_then(|s| s.parse::<usize>().ok());
            let search = target.is_instance_of::<HtmlInputElement>();
            if e.shift_key() {
                return (browsing && search && e.key() == "Tab")
                    .then(|| intercept(&e, Command::Focus(Focus::Provider(group))))
                    .flatten();
            }
            match e.key().as_str() {
                "Escape" => intercept(&e, Command::Close(true)),
                "ArrowLeft" if browsing && search => {
                    intercept(&e, Command::Focus(Focus::Provider(group)))
                }
                "ArrowRight" if provider.is_some() => intercept(&e, Command::Focus(Focus::Search)),
                "ArrowUp" | "ArrowDown" => {
                    let down = e.key() == "ArrowDown";
                    if let Some(at) = provider {
                        intercept(
                            &e,
                            Command::Focus(Focus::Provider(neighbor(at, count, down))),
                        )
                    } else {
                        intercept(&e, Command::Move(down))
                    }
                }
                "Enter"
                    if search
                        && target.dyn_ref::<HtmlInputElement>()?.value() == rendered_query =>
                {
                    intercept(&e, Command::Pick(selected?))
                }
                _ => None,
            }
        }
    }
}

impl Picker {
    pub fn open(&self) -> bool {
        self.popup.is_some()
    }

    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    pub fn reconcile(&mut self, config: &Value, runtime: &str) {
        if self
            .popup
            .as_ref()
            .is_some_and(|p| p.catalog != Catalog::load(config, runtime))
        {
            // Never accept a different model at the old highlighted index.
            self.cancel();
        }
    }

    pub fn update(
        &mut self,
        ctx: &Context<Chat>,
        command: Command,
        selection: &mut Value,
        runtime: &str,
    ) -> bool {
        if let Command::Toggle(touch) = command {
            if self.open() {
                self.cancel();
                self.focus = Some(Focus::Composer);
                return false;
            }
            let catalog = Catalog::load(&ctx.props().config, runtime);
            let group = catalog
                .providers
                .iter()
                .position(|p| selection["instanceId"] == p.id)
                .unwrap_or(0);
            let outside = |event| {
                let link = ctx.link().clone();
                EventListener::new(&document(), event, move |e| {
                    if e.target_dyn_into::<Element>()
                        .and_then(|el| el.closest(".model-picker,.model-trigger").ok().flatten())
                        .is_none()
                    {
                        link.send_message(Action::Picker(Command::Close(false)));
                    }
                })
            };
            let mut popup = Popup {
                catalog,
                group,
                query: String::new(),
                found: vec![],
                cursor: 0,
                _outside: [outside("pointerdown"), outside("focusin")],
            };
            popup.show_group(group, selection);
            self.popup = Some(popup);
            self.focus = Some(if touch { Focus::Panel } else { Focus::Search });
            self.scroll = true;
            return false;
        }
        let Some(p) = &mut self.popup else {
            return false;
        };
        match command {
            Command::Close(return_focus) => {
                self.cancel();
                self.focus = return_focus.then_some(Focus::Composer);
            }
            Command::Filter(text) => {
                p.query = text;
                p.found = p.catalog.results(p.group, &p.query);
                p.cursor = 0;
                self.scroll = true;
            }
            Command::Move(next) => {
                p.cursor = neighbor(p.cursor, p.found.len(), next);
                self.scroll = true;
            }
            Command::Cycle(next) if !p.catalog.providers.is_empty() => {
                p.show_group(
                    neighbor(p.group, p.catalog.providers.len(), next),
                    selection,
                );
                self.scroll = true;
                self.focus = Some(Focus::Search);
            }
            Command::Group(group, touch) if group < p.catalog.providers.len() => {
                p.show_group(group, selection);
                self.scroll = true;
                self.focus = Some(if touch { Focus::Panel } else { Focus::Search });
            }
            Command::Focus(target) => self.focus = Some(target),
            Command::Pick(i) if p.found.contains(&i) => {
                let model = &p.catalog.models[i];
                let provider = &p.catalog.providers[model.provider];
                let changed =
                    selection["instanceId"] != provider.id || selection["model"] != model.slug;
                if changed {
                    // Options belong to the old model. Do not transfer them
                    // across providers, or edit any provider / project defaults.
                    *selection = json!({"instanceId":provider.id,"model":model.slug});
                }
                self.cancel();
                self.focus = Some(Focus::Composer);
                return changed;
            }
            _ => {}
        }
        false
    }

    pub fn rendered(&mut self, composer: &NodeRef) {
        let by_id = |id: &str| {
            document()
                .get_element_by_id(id)?
                .dyn_into::<HtmlElement>()
                .ok()
        };
        if let Some(target) = self.focus.take() {
            let node = match target {
                Focus::Composer => composer.cast::<HtmlElement>(),
                Focus::Panel => by_id("model-picker"),
                Focus::Search => by_id("model-query"),
                Focus::Provider(i) => by_id(&format!("model-group-{i}")),
            };
            if let Some(node) = node {
                let _ = node.focus();
            }
        }
        if std::mem::take(&mut self.scroll)
            && let Some(list) = by_id("model-options")
            && let Ok(Some(active)) = list.query_selector("[data-highlighted=true]")
            && let Ok(row) = active.dyn_into::<HtmlElement>()
        {
            let top = row.offset_top();
            let bottom = top + row.offset_height();
            if top < list.scroll_top() {
                list.set_scroll_top(top);
            } else if bottom > list.scroll_top() + list.client_height() {
                list.set_scroll_top(bottom - list.client_height());
            }
        }
    }

    pub fn trigger(
        &self,
        ctx: &Context<Chat>,
        current: &Value,
        selection: &Value,
        disabled: bool,
        keys: Keys,
    ) -> Html {
        let active = rows(current, "models")
            .iter()
            .find(|m| m["slug"] == selection["model"]);
        let name = active
            .and_then(|m| m["name"].as_str())
            .filter(|n| !n.is_empty())
            .or_else(|| selection["model"].as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("모델 선택");
        let label = current["displayName"]
            .as_str()
            .or_else(|| selection["instanceId"].as_str())
            .unwrap_or("");
        let title = if label.is_empty() {
            name.to_owned()
        } else {
            format!("{label} · {name}")
        };
        html! {
            <button type="button" class="model-trigger" {disabled}
              aria-label={format!("모델 선택: {title}")} aria-haspopup="dialog"
              aria-expanded={self.open().to_string()} aria-controls={self.open().then_some("model-picker")}
              title={title} onkeydown={ctx.link().batch_callback(move |e:KeyboardEvent| keys.toggle(&e))}
              onclick={ctx.link().callback(|e:MouseEvent|Action::Picker(Command::Toggle(touch(&e))))}>
                if !label.is_empty() { <small class="cut">{label}</small> }
                <span class="cut">{name}</span>
                <svg width="10" height="6" viewBox="0 0 10 6" aria-hidden="true">
                    <path d="M1 1l4 4 4-4" stroke="currentColor" stroke-width="1.4" fill="none"/>
                </svg>
            </button>
        }
    }

    pub fn view(&self, ctx: &Context<Chat>, selection: &Value) -> Html {
        let Some(p) = &self.popup else {
            return Html::default();
        };
        let link = ctx.link();
        let keys = Keys::new(&ctx.props().config);
        let search = !p.query.trim().is_empty();
        let active = p.found.get(p.cursor).map(|id| format!("model-entry-{id}"));
        let compact = p.catalog.models.len() <= 6 && p.catalog.providers.len() <= 4;
        html! {<section id="model-picker" class={classes!("model-picker",compact.then_some("compact"))} role="dialog" aria-label="제공자 및 모델 선택" tabindex="-1"
            onkeydown={link.batch_callback(p.keyboard(keys))}>
            if !search && !p.catalog.providers.is_empty(){
                <div class="model-groups" role="toolbar" aria-label="제공자" aria-orientation="vertical">
                  {for p.catalog.providers.iter().enumerate().map(|(i,group)| {
                      html!{<button type="button" data-provider-index={i.to_string()} id={format!("model-group-{i}")}
                          title={group.name.clone()} aria-pressed={(i==p.group).to_string()} tabindex={if i==p.group{"0"}else{"-1"}}
                          onclick={link.callback(move|e:MouseEvent|Action::Picker(Command::Group(i,touch(&e))))}>
                          <span class="cut">{&group.name}</span>
                          if group.duplicate { <small class="cut">{&group.id}</small> }
                      </button>}
                  })}
                </div>
            }
            <div class="model-main">
                <div class="model-filter">
                    <svg width="16" height="16" viewBox="0 0 20 20" stroke="currentColor" fill="none" stroke-width="1.6" aria-hidden="true">
                        <circle cx="8" cy="8" r="5.5"/><path d="M12 12l5 5"/>
                    </svg>
                    <input id="model-query" role="combobox" aria-label="모델 검색" placeholder="모델 검색…"
                        aria-expanded="true" aria-controls="model-options" aria-autocomplete="list" aria-activedescendant={active}
                        autocomplete="off" spellcheck="false" value={p.query.clone()}
                        oninput={link.callback(|e:InputEvent|Action::Picker(Command::Filter(field(e))))}/>
                    <button class="subtle" type="button" aria-label="모델 선택 닫기"
                      onclick={link.callback(|_|Action::Picker(Command::Close(true)))}>{"×"}</button>
                </div>
                <div id="model-options" role="listbox" aria-label="선택 가능한 모델">
                    if p.found.is_empty() {
                        <p>{if search{"일치하는 모델이 없습니다."}else{"현재 선택할 수 있는 모델이 없습니다."}}</p>
                    }
                    {for p.found.iter().enumerate().map(|(row,&i)|{
                        let m=&p.catalog.models[i];
                        let provider=&p.catalog.providers[m.provider];
                        let chosen=selection["instanceId"]==provider.id && selection["model"]==m.slug;
                        let detail=if search && provider.duplicate {format!("{} · {}",provider.name,provider.id)}
                            else if search && !m.sub.is_empty() { format!("{} · {}",provider.name,m.sub) }
                            else if search {provider.name.clone()} else {m.sub.clone()};
                        html!{<button type="button" role="option" key={i} id={format!("model-entry-{i}")} tabindex="-1"
                            title={format!("{} · {}",provider.name,m.slug)} data-highlighted={(row==p.cursor).to_string()}
                            aria-selected={chosen.to_string()} onclick={link.callback(move|_|Action::Picker(Command::Pick(i)))}>
                            <span class="cut">{&m.name}</span>
                            if !detail.is_empty() { <small class="cut">{detail}</small> }
                            if chosen {<span aria-hidden="true" class="model-check">{"✓"}</span>}
                        </button>}
                    })}
                </div>
            </div>
        </section>}
    }
}

fn touch(e: &MouseEvent) -> bool {
    e.dyn_ref::<web_sys::PointerEvent>()
        .is_some_and(|p| p.pointer_type() == "touch")
}
