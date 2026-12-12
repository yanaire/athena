use super::*;
use gloo_events::EventListener;
use gloo_net::http::{Request, Response};
use serde_json::json;
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::{EventSource, HtmlInputElement, HtmlTextAreaElement, MessageEvent};
use yew::prelude::*;

mod asset;
mod guest;
mod keyboard;
mod rpc;
mod thread;
mod voice;
mod workspace;

fn window() -> web_sys::Window {
    web_sys::window().expect("Open the app in a browser")
}
fn document() -> web_sys::Document {
    window().document().unwrap()
}
fn replace(path: &str) {
    let _ = window()
        .history()
        .and_then(|h| h.replace_state_with_url(&JsValue::NULL, "", Some(path)));
}
fn network(_: impl std::fmt::Debug) -> String {
    "서버에 연결하지 못했습니다.".into()
}
fn error(body: &Value) -> String {
    match s(body, "reason") {
        "missing-key" => "음성 설정에서 API 키를 등록하세요.",
        "rejected-key" => "음성 제공자가 키를 거부했습니다.",
        "speech_busy" => "다른 음성 작업이 끝나면 다시 시도하세요.",
        "invalid_audio" => "녹음 데이터를 확인하세요.",
        "invalid" => "초대 링크를 확인하세요.",
        "inactive" => "이 게스트 공유는 종료되었습니다.",
        "used" => "이미 사용한 초대 링크입니다.",
        "empty" => "메시지를 쓰거나 첨부 파일을 선택하세요.",
        "busy" => "소유자가 앞선 제안을 처리할 때까지 기다려 주세요.",
        "files_busy" => "검토 대기 중인 파일의 용량이 한도에 도달했습니다.",
        "too_many_files" => "첨부 파일은 4개까지 가능합니다.",
        "too_large" => "메시지는 4,000자, 첨부 파일은 합계 10 MB까지 가능합니다.",
        "unsupported_file" => "빈 파일이거나 지원하지 않는 이미지입니다.",
        _ => body["message"]
            .as_str()
            .unwrap_or("요청을 처리하지 못했습니다."),
    }
    .into()
}
async fn decode(response: Response) -> Result<Value, String> {
    if response.status() == 204 {
        return Ok(Value::Null);
    }
    let value: Value = response.json().await.map_err(network)?;
    if response.ok() {
        Ok(value)
    } else {
        Err(error(&value))
    }
}
async fn get(url: &str) -> Result<Value, String> {
    decode(Request::get(url).send().await.map_err(network)?).await
}
async fn post(url: &str, body: Value) -> Result<Value, String> {
    decode(
        Request::post(url)
            .json(&body)
            .map_err(network)?
            .send()
            .await
            .map_err(network)?,
    )
    .await
}
struct Stream {
    source: EventSource,
    _listeners: Vec<EventListener>,
}
impl Stream {
    fn new(url: &str, on_data: Callback<Value>, status: Callback<bool>) -> Result<Self, String> {
        let source = EventSource::new(url).map_err(network)?;
        let connected = status.clone();
        let listeners = vec![
            EventListener::new(&source, "message", move |event| {
                if let Some(value) = event
                    .dyn_ref::<MessageEvent>()
                    .and_then(|m| m.data().as_string())
                    && let Ok(value) = serde_json::from_str(&value)
                {
                    on_data.emit(value);
                }
            }),
            EventListener::new(&source, "open", move |_| connected.emit(true)),
            EventListener::new(&source, "error", move |_| status.emit(false)),
        ];
        Ok(Self {
            source,
            _listeners: listeners,
        })
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.source.close();
    }
}
fn field(event: InputEvent) -> String {
    event.target_unchecked_into::<HtmlInputElement>().value()
}
fn textarea(event: InputEvent) -> String {
    event.target_unchecked_into::<HtmlTextAreaElement>().value()
}
fn logo() -> Html {
    html! {<div class="brand"><span class="logo">{"</>"}</span><strong title="비공식 T3 Code 포크">{"Code · Rust"}</strong></div>}
}
fn time(value: &str) -> String {
    let when = js_sys::Date::new(&JsValue::from_str(value));
    if when.value_of().is_nan() {
        return "".into();
    }
    format!(
        "{:02}.{:02} {:02}:{:02}",
        when.get_month() + 1,
        when.get_date(),
        when.get_hours(),
        when.get_minutes()
    )
}
fn id() -> String {
    window().crypto().unwrap().random_uuid()
}
fn busy() -> Html {
    html! {<span class="spinner" role="status" aria-label="불러오는 중"></span>}
}
fn alert(message: &str) -> Html {
    if message.is_empty() {
        return Html::default();
    }
    html! {<div role="alert" class="alert">{message}</div>}
}
#[wasm_bindgen(start)]
pub fn start() {
    workspace::init_theme();
    let root = document().get_element_by_id("app").expect("Missing root");
    if window().location().pathname().unwrap_or_default() == "/guest" {
        yew::Renderer::<guest::Page>::with_root(root).render();
    } else {
        yew::Renderer::<workspace::Page>::with_root(root).render();
    }
}
