use super::*;
use chat::Action;
use std::collections::HashMap;

pub(super) fn pending(projection: &Value) -> Option<&Value> {
    rows(projection, "runtimeRequests")
        .iter()
        .filter(|r| r["status"] == "pending")
        .find_map(|req| {
            rows(projection, "turnItems")
                .iter()
                .find(|t| t["id"] == req["id"])
        })
        .or_else(|| {
            rows(projection, "turnItems")
                .iter()
                .find(|t| t["secretStatus"] == "pending" && t["completedAt"].is_null())
        })
}

#[derive(Properties, PartialEq)]
pub(super) struct Props {
    pub item: Value,
    pub waiting: bool,
    pub thread: String,
    pub action: Callback<Action>,
}
pub(super) struct RequestCard {
    fields: HashMap<String, String>,
    chosen: HashMap<String, Vec<String>>,
}
pub(super) enum Msg {
    Answer(String, String),
    Select(String, String),
    Confirm,
    Decide(String),
    Cancel,
    Decline,
    Secret,
}
impl RequestCard {
    fn answers(&self, item: &Value) -> Option<Value> {
        let mut values = json!({});
        for q in rows(item, "questions") {
            let key = s(q, "id");
            let typed = self.fields.get(key).map_or("", String::as_str).trim();
            let mut selected = self.chosen.get(key).cloned().unwrap_or_default();
            if !typed.is_empty() {
                selected.push(typed.into());
            }
            let n = selected.len() as u64;
            if (q["required"] != false || n > 0) && n < q["minSelections"].as_u64().unwrap_or(1)
                || q["maxSelections"].as_u64().is_some_and(|max| n > max)
            {
                return None;
            }
            values[key] = if q["multiSelect"] == true {
                json!(selected)
            } else {
                json!(typed)
            };
        }
        Some(values)
    }
    fn question(&self, ctx: &Context<Self>, q: &Value) -> Html {
        let key = s(q, "id").to_owned();
        let multi = q["multiSelect"] == true;
        let answer = self.fields.get(&key).cloned().unwrap_or_default();
        let options = rows(q, "options");
        let custom = options.is_empty() || q["allowCustomAnswer"] == true;
        let has_answer = options.iter().any(|option| {
            option["value"]
                .as_str()
                .unwrap_or_else(|| s(option, "label"))
                == answer
        });
        html! {<fieldset>
            <legend>{s(q,"header")}</legend><p>{s(q,"question")}</p>
            {for options.iter().map(|entry|{
                let label=s(entry,"label");
                let value=entry["value"].as_str().unwrap_or(label).to_owned();
                let selected=if multi{self.chosen.get(&key).is_some_and(|v|v.contains(&value))}else{value==answer};
                let name=key.clone();
                let click=ctx.link().callback(move|_|if multi{Msg::Select(name.clone(),value.clone())}else{Msg::Answer(name.clone(),value.clone())});
                html!{<button class={classes!("answer",selected.then_some("selected"))} aria-pressed={selected.to_string()} onclick={click}>
                    <strong>{label}</strong><small>{s(entry,"description")}</small></button>}
            })}
            if custom{
                <input type="text" placeholder="직접 입력" value={if has_answer{String::new()}else{answer}}
                    oninput={ctx.link().callback(move|e|Msg::Answer(key.clone(),field(e)))}/>
            }
        </fieldset>}
    }
    fn private(&self, ctx: &Context<Self>) -> Html {
        let item = &ctx.props().item;
        let fields = rows(item, "fields");
        let enabled = !ctx.props().waiting;
        let input = |key: &str, label: &str, masked: bool| {
            html! {<label>{label}<input type={if masked{"password"}else{"text"}} autocomplete="off"
            oninput={ctx.link().callback({let key=key.to_owned();move|e|Msg::Answer(key.clone(),field(e))})}
            value={self.fields.get(key).cloned().unwrap_or_default()} disabled={!enabled}/></label>}
        };
        let filled = |k: &str| self.fields.get(k).is_some_and(|v| !v.trim().is_empty());
        let valid = if fields.is_empty() {
            filled("")
        } else {
            fields.iter().all(|f| filled(s(f, "name")))
        };
        html! {<div class="question secret">
            <span class="tag">{"비공개 입력"}</span><strong>{s(item,"label")}</strong><p>{s(item,"reason")}</p>
            if fields.is_empty(){ {input("","입력값",true)} }
            else{ {for fields.iter().map(|f|input(s(f,"name"),s(f,"label"),f["secret"]!=false))} }
            <div class="bar">
                <button class="primary" disabled={!enabled||!valid} onclick={ctx.link().callback(|_|Msg::Secret)}>
                    {if item["delivery"]=="file"{"파일로 전달"}else{"참조 전달"}}</button>
                <button disabled={!enabled} onclick={ctx.link().callback(|_|Msg::Decline)}>{"거절"}</button>
            </div>
        </div>}
    }
}
impl Component for RequestCard {
    type Message = Msg;
    type Properties = Props;
    fn create(ctx: &Context<Self>) -> Self {
        let fields = rows(&ctx.props().item, "questions")
            .iter()
            .filter_map(|q| Some((s(q, "id").to_string(), q["initialAnswer"].as_str()?.into())))
            .collect();
        Self {
            fields,
            chosen: HashMap::new(),
        }
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        if ctx.props().waiting {
            return false;
        }
        let p = ctx.props();
        let key = &p.item["id"];
        let command = match msg {
            Msg::Answer(field, value) => {
                self.fields.insert(field, value);
                return true;
            }
            Msg::Select(field, value) => {
                let data = self.chosen.entry(field).or_default();
                if data.contains(&value) {
                    data.retain(|v| v != &value);
                } else {
                    data.push(value);
                }
                return true;
            }
            Msg::Confirm => {
                let Some(answers) = self.answers(&p.item) else {
                    return false;
                };
                json!({"type":"runtime-request.respond","requestId":key,"answers":answers})
            }
            Msg::Decide(choice) => {
                json!({"type":"runtime-request.respond","requestId":key,"decision":choice})
            }
            Msg::Cancel => json!({"type":"thread.stop"}),
            Msg::Secret | Msg::Decline => {
                let answer = if matches!(msg, Msg::Decline) {
                    json!({"type":"decline"})
                } else if rows(&p.item, "fields").is_empty() {
                    json!({"type":"save","secret":self.fields.get("")})
                } else {
                    json!({"type":"save","values":self.fields})
                };
                self.fields.clear();
                p.action.emit(Action::Direct(
                    "secrets.answerRequest",
                    json!({"threadId":p.thread,"turnItemId":key,"answer":answer}),
                ));
                return true;
            }
        };
        p.action.emit(Action::Command(command));
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let p = ctx.props();
        let item = &p.item;
        let link = ctx.link();
        if item["type"] == "secret_request" {
            return self.private(ctx);
        }
        html! {<section class="question">
            <div class="bar"><strong>{"응답 필요"}</strong><small>{s(item,"title")}</small>
                <button class="subtle" disabled={p.waiting} onclick={link.callback(|_|Msg::Cancel)}>{"중지"}</button>
            </div>
            if item["type"]=="user_input_request"{
                {for rows(item,"questions").iter().map(|q|self.question(ctx,q))}
                <button class="primary" disabled={p.waiting||self.answers(item).is_none()} onclick={link.callback(|_|Msg::Confirm)}>{"답변 보내기"}</button>
            }else{
                <pre>{s(item,"prompt")}</pre>
                <div class="bar">
                    {for rows(item,"options").iter().map(|o|{
                        let key=s(o,"decision").to_string();
                        let label=match key.as_str(){
                            "accept"=>"한 번 허용","acceptForSession"=>"세션 동안 허용","decline"=>"거절","cancel"=>"취소",
                            _=>s(o,"label"),
                        };
                        let class=classes!((key=="accept").then_some("primary"));
                        html!{<button {class} disabled={p.waiting} onclick={link.callback(move|_|Msg::Decide(key.clone()))}>{label}</button>}
                    })}
                </div>
            }
        </section>}
    }
}
