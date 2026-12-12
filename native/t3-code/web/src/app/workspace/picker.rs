//! Browsing and starring never change the outgoing model. Only choosing a
//! row commits the provider and slug together. Star edits go to the current
//! authenticated host's settings, never provider setup or browser storage.
use super::*;
use crate::{model_favorites::can_edit, model_picker::Catalog};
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
    // Slot 0 is Favorites, then each provider in catalog order.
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
    Star(usize),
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
    fn results(&self) -> Vec<usize> {
        self.catalog.results(self.group.checked_sub(1), &self.query)
    }

    fn show_group(&mut self, group: usize, selection: &Value) {
        self.query.clear();
        self.group = group;
        self.found = self.results();
        self.cursor = self
            .found
            .iter()
            .position(|&i| {
                self.catalog.providers[self.catalog.models[i].provider].id
                    == selection["instanceId"]
                    && self.catalog.models[i].slug == selection["model"]
            })
            .unwrap_or(0);
    }

    fn keyboard(&self, keys: Keys) -> impl Fn(KeyboardEvent) -> Option<Action> + 'static {
        let selected = self.found.get(self.cursor).copied();
        let group = self.group;
        let count = self.catalog.providers.len() + 1;
        let browsing = self.query.trim().is_empty() && count > 1;
        let rendered_query = self.query.clone();
        move |e| {
            // The search lives outside the send form. Let even the final
            // Safari 229 / IME Escape or Enter complete without a click.
            e.stop_propagation();
            let target = e.target_dyn_into::<Element>()?;
            if target.has_attribute("data-model-star") {
                // Native buttons also fire click for modified Enter and repeats.
                if matches!(e.key().as_str(), "Enter" | " ")
                    && (keyboard::reserved(&e)
                        || e.repeat()
                        || e.ctrl_key()
                        || e.meta_key()
                        || e.shift_key()
                        || e.alt_key())
                {
                    e.prevent_default();
                }
                if e.key() != "Escape" {
                    return None;
                }
            }
            if keyboard::reserved(&e) {
                return None;
            }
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
        self.popup = None;
        self.focus = None;
        self.scroll = false;
    }

    pub fn reconcile(&mut self, config: &Value, runtime: &str) {
        let Some(p) = self.popup.as_mut() else {
            return;
        };
        let next = Catalog::load(config, runtime);
        if next.providers != p.catalog.providers || next.models != p.catalog.models {
            // Never accept a different model at the old highlighted index.
            self.cancel();
        } else if next.favorites != p.catalog.favorites {
            let selected = p.found.get(p.cursor).copied();
            p.catalog.favorites = next.favorites;
            p.found = p.results();
            // Reordering keeps the actual highlighted model. If that model
            // left Favorites, require a fresh arrow press before Enter.
            p.cursor = p
                .found
                .iter()
                .position(|&i| Some(i) == selected)
                .unwrap_or(p.found.len());
            self.scroll = true;
            if document()
                .active_element()
                .and_then(|el| el.get_attribute("data-model-star"))
                .and_then(|index| index.parse::<usize>().ok())
                .is_some_and(|i| !p.found.contains(&i))
            {
                self.focus = Some(Focus::Panel);
            }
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
            let group = if catalog.results(None, "").is_empty() {
                catalog
                    .providers
                    .iter()
                    .position(|p| selection["instanceId"] == p.id)
                    .unwrap_or(0)
                    + 1
            } else {
                0
            };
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
                p.found = p.results();
                p.cursor = 0;
                self.scroll = true;
            }
            Command::Move(next) => {
                p.cursor = if p.cursor < p.found.len() {
                    neighbor(p.cursor, p.found.len(), next)
                } else if next {
                    0
                } else {
                    p.found.len().saturating_sub(1)
                };
                self.scroll = true;
            }
            Command::Cycle(next) if !p.catalog.providers.is_empty() => {
                p.show_group(
                    neighbor(p.group, p.catalog.providers.len() + 1, next),
                    selection,
                );
                self.scroll = true;
                self.focus = Some(Focus::Search);
            }
            Command::Group(group, touch) if group <= p.catalog.providers.len() => {
                p.show_group(group, selection);
                self.scroll = true;
                self.focus = Some(if touch { Focus::Panel } else { Focus::Search });
            }
            Command::Focus(target) => self.focus = Some(target),
            Command::Star(i) if p.found.contains(&i) => {
                let props = ctx.props();
                if !can_edit(&props.config, &props.session.auth) {
                    return false;
                }
                let model = &p.catalog.models[i];
                let provider = &p.catalog.providers[model.provider];
                props.onstar.emit((
                    s(&props.config["environment"], "environmentId").to_owned(),
                    provider.id.clone(),
                    model.slug.clone(),
                ));
            }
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
            .find(|m| m["isCustom"] != true && m["slug"] == selection["model"]);
        let name = active
            .and_then(|m| m["name"].as_str())
            .filter(|n| !n.is_empty())
            .or_else(|| {
                crate::model_preferences::custom_name(
                    &ctx.props().config,
                    current,
                    s(selection, "model"),
                )
            })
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
        let cross_provider = search || p.group == 0;
        let editable = can_edit(&ctx.props().config, &ctx.props().session.auth);
        let active = p.found.get(p.cursor).map(|id| format!("model-entry-{id}"));
        let compact = p.catalog.models.len() <= 6 && p.catalog.providers.len() <= 4;
        html! {<section id="model-picker" class={classes!("model-picker",compact.then_some("compact"))} role="dialog" aria-label="제공자 및 모델 선택" tabindex="-1"
            onkeydown={link.batch_callback(p.keyboard(keys))}>
            if !search && !p.catalog.providers.is_empty(){
                <div class="model-groups" role="toolbar" aria-label="제공자" aria-orientation="vertical">
                  <button type="button" data-provider-index="0" id="model-group-0"
                      aria-pressed={(p.group==0).to_string()} tabindex={if p.group==0{"0"}else{"-1"}}
                      onclick={link.callback(|e:MouseEvent|Action::Picker(Command::Group(0,touch(&e))))}>
                      <span class="cut">{"즐겨찾기"}</span>
                  </button>
                  {for p.catalog.providers.iter().enumerate().map(|(index,group)| {
                      let i=index+1;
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
                        <p>{if search{"일치하는 모델이 없습니다."}else if p.group==0{"즐겨찾기한 모델이 없습니다."}else{"현재 선택할 수 있는 모델이 없습니다."}}</p>
                    }
                    {for p.found.iter().enumerate().map(|(row,&i)|{
                        let m=&p.catalog.models[i];
                        let provider=&p.catalog.providers[m.provider];
                        let chosen=selection["instanceId"]==provider.id && selection["model"]==m.slug;
                        let account=if provider.duplicate {format!("{} · {}",provider.name,provider.id)} else {provider.name.clone()};
                        let detail=if !cross_provider {m.sub.clone()}
                            else if !m.sub.is_empty() && !provider.duplicate {format!("{} · {}",account,m.sub)}
                            else {account.clone()};
                        let starred=p.catalog.starred(i);
                        let label=if starred{"즐겨찾기에서 제거"}else{"즐겨찾기 추가"};
                        html!{<div key={i} class="model-line" role="presentation">
                           <button type="button" role="option" id={format!("model-entry-{i}")} tabindex="-1"
                               title={format!("{} · {}",account,m.slug)} data-highlighted={(row==p.cursor).to_string()}
                               aria-selected={chosen.to_string()} onclick={link.callback(move|_|Action::Picker(Command::Pick(i)))}>
                              <span class="model-label">
                                  <span class="cut">{&m.name}</span>
                                  if !detail.is_empty() { <small class="cut">{detail}</small> }
                              </span>
                              if chosen {<span aria-hidden="true" class="model-check">{"✓"}</span>}
                           </button>
                           if editable || starred {
                              <button type="button" class="model-star" disabled={!editable}
                                  data-model-star={i.to_string()} aria-pressed={starred.to_string()}
                                  title={if editable{label}else{"즐겨찾기 · 읽기 전용"}}
                                  aria-label={format!("{}: {} · {}",if editable{label}else{"즐겨찾기"},m.name,account)}
                                  onclick={link.callback(move|e:MouseEvent|{e.stop_propagation();Action::Picker(Command::Star(i))})}>
                                  <svg width="16" height="16" viewBox="0 0 24 24" fill={if starred{"currentColor"}else{"none"}}
                                      stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true">
                                      <path d="M12 2.8l2.9 6 6.6.9-4.8 4.6 1.2 6.5-5.9-3.1-5.9 3.1 1.2-6.5-4.8-4.6 6.6-.9z"/>
                                  </svg>
                              </button>
                           }
                        </div>}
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
