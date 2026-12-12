use super::*;
use web_sys::{Event as Change, HtmlSelectElement};
#[derive(Properties, PartialEq)]
pub(in crate::app) struct Props {
    pub write: bool,
}
pub(in crate::app) struct Settings {
    prefs: Prefs,
    status: Value,
    keys: Value,
    models: Value,
    voices: Value,
    cloud: Value,
    query: String,
    service: String,
    key: String,
    busy: bool,
    message: String,
    remove: String,
}
pub(in crate::app) enum Msg {
    Refresh,
    Received(String, rpc::Reply),
    Edit(&'static str, String),
    Toggle(&'static str, bool),
    Call(String, Value),
    Remove(String),
    Save(bool),
}
fn choose(
    ctx: &Context<Settings>,
    field: &'static str,
    label: &str,
    current: &str,
    items: Vec<(String, String)>,
) -> Html {
    let on = ctx.link().callback(move |e: Change| {
        Msg::Edit(
            field,
            e.target_unchecked_into::<HtmlSelectElement>().value(),
        )
    });
    html! {<label class="field">{label.to_string()}
        <select aria-label={label.to_owned()} onchange={on}>
            {for items.into_iter().map(|(id,text)|html!{<option selected={id==current} value={id.clone()}>{text}</option>})}
        </select>
    </label>}
}
fn options(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}
fn toggle(ctx: &Context<Settings>, field: &'static str, label: &str, checked: bool) -> Html {
    let on = ctx.link().callback(move |e: Change| {
        Msg::Toggle(
            field,
            e.target_unchecked_into::<HtmlInputElement>().checked(),
        )
    });
    html! {<label class="check"><input type="checkbox" {checked} onchange={on}/>{label.to_owned()}</label>}
}
fn edit(ctx: &Context<Settings>, field: &'static str) -> Callback<InputEvent> {
    ctx.link().callback(move |e: InputEvent| {
        Msg::Edit(field, e.target_unchecked_into::<HtmlInputElement>().value())
    })
}
impl Settings {
    fn fetch(ctx: &Context<Self>, path: String, input: Option<Value>) {
        ctx.link().send_future(async move {
            let uri = format!("/api/voice/{path}");
            let result = if let Some(data) = input {
                post(&uri, data).await
            } else {
                get(&uri).await
            };
            Msg::Received(path, result)
        });
    }
    fn catalog(&self, ctx: &Context<Self>, speak: bool) -> Html {
        let path = if speak {
            "synthesis/local/models"
        } else {
            "models"
        };
        let list = if speak { &self.voices } else { &self.models };
        let query = self.query.trim().to_lowercase();
        let disabled = self.busy || !ctx.props().write;
        let link = ctx.link();
        html! {<details class="voice-models">
            <summary>{if speak{"호스트의 읽기 모델"}else{"호스트의 받아쓰기 모델"}}</summary>
            <input type="search" placeholder="모델 검색" value={self.query.clone()} oninput={edit(ctx,"query")}/>
            {for rows(list,"models").iter().filter(|m|s(m,"name").to_lowercase().contains(&query)).map(|m|{
                let id=s(m,"id").to_string();
                let input=json!({"modelId":id});
                let installed=if speak{&m["install"]}else{m};
                let size=installed["size"].as_u64().unwrap_or_default()/1_000_000;
                let ready=installed["state"]=="installed";
                let act=|name:&'static str|{let input=input.clone();link.callback(move|_|Msg::Call(format!("{path}/{name}"),input.clone()))};
                let remove=id.clone();
                html!{<div class="bar">
                    <div class="cut" title={s(m,"description").to_owned()}>{s(m,"name")}<small>{format!("   {size} MB")}</small></div>
                    if ready{
                        if !speak{
                            if m["active"]==true{<small>{"선택됨"}</small>}
                            else{<button {disabled} onclick={act("select")}>{"선택"}</button>}
                        }
                        if ctx.props().write{
                            if self.remove==id{<button {disabled} class="failed" onclick={act("remove")}>{"제거 확인"}</button>}
                            else{<button {disabled} onclick={link.callback(move|_|Msg::Remove(remove.clone()))}>{"제거"}</button>}
                        }
                    }else if ctx.props().write{
                        if installed["state"]=="downloading"||installed["state"]=="verifying"{
                            <button onclick={act("cancel")}>{"취소"}</button>
                        }else{<button {disabled} onclick={act("download")}>{"다운로드"}</button>}
                    }
                </div>}
            })}
        </details>}
    }
}
impl Component for Settings {
    type Properties = Props;
    type Message = Msg;
    fn create(ctx: &Context<Self>) -> Self {
        ctx.link().send_message(Msg::Refresh);
        Self {
            prefs: Prefs::load(),
            status: Value::Null,
            keys: Value::Null,
            models: Value::Null,
            voices: Value::Null,
            cloud: Value::Null,
            query: String::new(),
            service: "openai".into(),
            key: String::new(),
            busy: false,
            message: String::new(),
            remove: String::new(),
        }
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        let p = &mut self.prefs;
        match msg {
            Msg::Refresh => {
                for path in ["status", "cloud/keys", "models", "synthesis/local/models"] {
                    Self::fetch(ctx, path.into(), None);
                }
            }
            Msg::Call(path, value) => {
                self.message.clear();
                self.remove.clear();
                let data = (!path.ends_with("/models")).then_some(value);
                if data.is_some() {
                    self.busy = true;
                }
                Self::fetch(ctx, path, data)
            }
            Msg::Received(path, result) => {
                let edit = !matches!(path.as_str(), "status" | "models" | "cloud/keys")
                    && !path.ends_with("/models");
                if edit {
                    self.busy = false;
                }
                match result {
                    Ok(data) => match path.as_str() {
                        "status" => self.status = data,
                        "cloud/keys" => self.keys = data,
                        "models" => self.models = data,
                        "synthesis/local/models" => self.voices = data,
                        path if path.ends_with("/models") => {
                            if path == format!("synthesis/{}/models", p.speaker) {
                                p.speech_model = s(&data, "defaultModel").into();
                                self.cloud = data;
                            }
                        }
                        _ => {
                            self.message = "저장했습니다.".into();
                            ctx.link().send_message(Msg::Refresh);
                        }
                    },
                    Err(error) => self.message = error,
                }
            }
            Msg::Toggle(field, value) => match field {
                "stream" => p.stream = value,
                "translate" => p.translate = value,
                "filter" => p.filter = value,
                "fillers" => p.fillers = value,
                "clean" => p.clean = value,
                "skip" => p.skip_code = value,
                _ => {}
            },
            Msg::Edit(field, value) => match field {
                "language" => p.language = value,
                "service" => p.service = value,
                "mode" => p.mode = value,
                "model" => p.model = value,
                "dictionary" => p.dictionary = value,
                "speaker" => {
                    p.speaker = value;
                    p.voice.clear();
                    p.speech_model = if p.speaker == "local" {
                        "kokoro-82m".into()
                    } else {
                        String::new()
                    };
                    self.cloud = Value::Null;
                }
                "speech_model" => {
                    p.speech_model = value;
                    p.voice.clear();
                }
                "voice" => p.voice = value,
                "speed" => p.speed = value.parse::<f64>().unwrap_or(1.).clamp(0.7, 1.5),
                "query" => self.query = value,
                "key" => self.key = value,
                "provider" => {
                    self.service = value;
                    self.key.clear();
                }
                _ => {}
            },
            Msg::Remove(id) => self.remove = id,
            Msg::Save(clear) => {
                let key = std::mem::take(&mut self.key);
                ctx.link().send_message(Msg::Call(
                    format!("cloud/{}/key", self.service),
                    json!({"key":(!clear).then(||key.trim())}),
                ));
            }
        }
        p.save();
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let p = &self.prefs;
        let link = ctx.link();
        let services = options(&[
            ("local", "호스트에서 처리"),
            ("openai", "OpenAI"),
            ("openrouter", "OpenRouter"),
            ("xai", "xAI"),
            ("elevenlabs", "ElevenLabs"),
        ]);
        let voices = if p.speaker == "local" {
            &self.voices
        } else {
            &self.cloud
        };
        let picker = rows(voices, "models")
            .iter()
            .map(|m| (s(m, "id").into(), s(m, "name").into()))
            .collect();
        let current = rows(voices, "models")
            .iter()
            .find(|m| m["id"] == p.speech_model);
        let mut names = vec![(String::new(), "기본 목소리".to_string())];
        if let Some(m) = current {
            names.extend(rows(m, "voices").iter().filter_map(|v| {
                v.as_str().map(|id| {
                    (
                        id.to_string(),
                        m["voiceNames"][id].as_str().unwrap_or(id).to_string(),
                    )
                })
            }));
        }
        let provider = p.speaker.clone();
        html! {<div class="voice-settings">
            <div class="bar"><strong>{"받아쓰기"}</strong><button onclick={link.callback(|_|Msg::Refresh)}>{"새로고침"}</button>
                if self.busy{ {busy()} } <small role="status">{&self.message}</small></div>
            {choose(ctx,"service","음성 인식",&p.service,services.clone())}
            {choose(ctx,"language","음성 언어",&p.language,options(&[("auto","자동"),("ko","한국어"),("en","English"),("ja","日本語"),("zh","中文"),("de","Deutsch"),("fr","Français"),("es","Español")]))}
            {choose(ctx,"mode","단축키 모드",&p.mode,options(&[("auto","자동"),("toggle","한 번씩 눌러 전환"),("hold","누르는 동안")]))}
            if p.service=="local"{
                <small>{s(&self.status,"model")}{if self.status["state"]=="missing-model"{" · 설치 필요"}else{""}}</small>
                {toggle(ctx,"stream","실시간 인식",p.stream)}
                {toggle(ctx,"translate","영어로 번역",p.translate)}
            }else{
                <small>{"녹음을 선택한 외부 서비스에 전송합니다."}</small>
                if p.service=="openrouter"{<input aria-label="받아쓰기 모델" value={p.model.clone()} oninput={edit(ctx,"model")}/>}
            }
            {toggle(ctx,"filter","무음 걸러내기",p.filter)}
            {toggle(ctx,"fillers","추임새 제거",p.fillers)}
            {toggle(ctx,"clean","받아쓴 문장과 작성 중인 초안을 텍스트 생성 모델로 보내 다듬기",p.clean)}
            <textarea aria-label="사용자 사전" placeholder="T3 Code = 티쓰리 코드" value={p.dictionary.clone()}
                oninput={link.callback(|e|Msg::Edit("dictionary",textarea(e)))}/>
            {self.catalog(ctx,false)}
            <h3>{"읽어주기"}</h3>
            {choose(ctx,"speaker","음성 제공자",&p.speaker,options(&[("system","브라우저 기본 음성"),("local","호스트에서 처리"),("openrouter","OpenRouter"),("xai","xAI"),("elevenlabs","ElevenLabs"),("off","사용 안 함")]))}
            if !matches!(p.speaker.as_str(),"system"|"off"){
                if p.speaker!="local"{
                    <small>{"읽기를 누르면 선택한 제공자에 본문을 전송합니다."}</small>
                    <button onclick={link.callback(move|_|Msg::Call(format!("synthesis/{provider}/models"),Value::Null))}>{"목소리 불러오기"}</button>
                }
                {choose(ctx,"speech_model","읽기 모델",&p.speech_model,picker)}
                {choose(ctx,"voice","목소리",&p.voice,names)}
            }
            <label class="field">{format!("속도 {:.2}×",p.speed)}<input type="range" min="0.7" max="1.5" step="0.05" value={p.speed.to_string()} oninput={edit(ctx,"speed")}/></label>
            {toggle(ctx,"skip","코드 블록 건너뛰기",p.skip_code)}
            {self.catalog(ctx,true)}
            if ctx.props().write{
                <h3>{"클라우드 API 키"}</h3>
                {choose(ctx,"provider","서비스",&self.service,services.into_iter().skip(1).collect())}
                <input type="password" autocomplete="off" placeholder="API 키" value={self.key.clone()} oninput={edit(ctx,"key")}/>
                <div class="bar">
                    <button disabled={self.busy||self.key.trim().is_empty()} onclick={link.callback(|_|Msg::Save(false))}>{"저장"}</button>
                    if self.keys[&self.service]==true{<button disabled={self.busy} onclick={link.callback(|_|Msg::Save(true))}>{"키 삭제"}</button>}
                </div>
            }
        </div>}
    }
}
