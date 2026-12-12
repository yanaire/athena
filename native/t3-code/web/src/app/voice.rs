//! Browser microphone, paired-host dictation and playback. Credentials are
//! stored by the host. Only per-browser preferences go in local storage.
use super::*;
use futures_channel::mpsc;
use futures_util::{
    SinkExt, StreamExt,
    future::{AbortHandle, Abortable},
};
use gloo_net::websocket::{Message, futures::WebSocket};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioContext, AudioProcessingEvent, MediaStream, MediaStreamAudioSourceNode, MediaStreamTrack,
    ScriptProcessorNode,
};
mod reader;
mod settings;
pub(super) use reader::Read;
pub(super) use settings::Settings;
const KEY: &str = "t3-voice-v1";
const LIMIT: usize = 300 * 16000;

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Prefs {
    language: String,
    service: String,
    model: String,
    stream: bool,
    translate: bool,
    clean: bool,
    filter: bool,
    fillers: bool,
    dictionary: String,
    mode: String,
    speaker: String,
    speech_model: String,
    voice: String,
    speed: f64,
    skip_code: bool,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            language: "auto".into(),
            service: "local".into(),
            model: "openai/whisper-large-v3-turbo".into(),
            stream: true,
            translate: false,
            clean: false,
            filter: true,
            fillers: true,
            dictionary: String::new(),
            mode: "auto".into(),
            speaker: "system".into(),
            speech_model: String::new(),
            voice: String::new(),
            speed: 1.,
            skip_code: true,
        }
    }
}
impl Prefs {
    fn load() -> Self {
        window()
            .local_storage()
            .ok()
            .flatten()
            .and_then(|s| s.get_item(KEY).ok().flatten())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
    fn save(&self) {
        if let Some(store) = window().local_storage().ok().flatten()
            && let Ok(data) = serde_json::to_string(self)
        {
            let _ = store.set_item(KEY, &data);
        }
    }
    fn options(&self) -> Value {
        let words:Vec<_>=self.dictionary.lines().filter_map(|entry|{
            let (term,aliases)=entry.split_once('=').unwrap_or((entry,""));
            (!term.trim().is_empty()).then(||json!({"term":term.trim(),"aliases":aliases.split(',').map(str::trim).filter(|s|!s.is_empty()).collect::<Vec<_>>()}))
        }).collect();
        json!({"speechLanguage":self.language,"speechCustomWords":words,"speechTranslateToEnglish":self.translate,
            "speechRemoveFillerWords":self.fillers,"speechSilenceFiltering":self.filter})
    }
}
struct Tracks(MediaStream);
impl Drop for Tracks {
    fn drop(&mut self) {
        for item in self.0.get_tracks() {
            if let Ok(track) = item.dyn_into::<MediaStreamTrack>() {
                track.stop();
            }
        }
    }
}
struct ContextGuard(AudioContext);
impl Drop for ContextGuard {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}
pub(super) struct Capture {
    _audio: ContextGuard,
    _tracks: Tracks,
    source: MediaStreamAudioSourceNode,
    node: ScriptProcessorNode,
    _event: EventListener,
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.node.disconnect();
        let _ = self.source.disconnect();
    }
}
impl Capture {
    async fn start(callback: Callback<Vec<f32>>) -> Result<Self, String> {
        let constraints = web_sys::MediaStreamConstraints::new();
        constraints.set_audio_bool(true);
        let devices = window()
            .navigator()
            .media_devices()
            .map_err(|_| "HTTPS 또는 이 컴퓨터의 로컬 주소로 접속하세요.")?;
        let options = web_sys::AudioContextOptions::new();
        options.set_sample_rate(16000.);
        let audio = ContextGuard(
            AudioContext::new_with_context_options(&options)
                .or_else(|_| AudioContext::new())
                .map_err(network)?,
        );
        let _ = audio.0.resume();
        let promise = devices
            .get_user_media_with_constraints(&constraints)
            .map_err(network)?;
        let value = JsFuture::from(promise)
            .await
            .map_err(|_| "브라우저의 마이크 사용 권한과 입력 장치를 확인하세요.")?;
        let tracks = Tracks(value.dyn_into::<MediaStream>().map_err(network)?);
        let source = audio
            .0
            .create_media_stream_source(&tracks.0)
            .map_err(network)?;
        let node=audio.0.create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(4096,1,1).map_err(network)?;
        let step = f64::from(audio.0.sample_rate()) / 16000.;
        let mut offset = 0f64;
        let event = EventListener::new(&node, "audioprocess", move |event| {
            let Some(e) = event.dyn_ref::<AudioProcessingEvent>() else {
                return;
            };
            let Ok(chunk) = e.input_buffer().and_then(|b| b.get_channel_data(0)) else {
                return;
            };
            let mut samples = Vec::with_capacity(chunk.len());
            while offset < chunk.len() as f64 {
                let value = chunk[offset as usize];
                samples.push(if value.is_finite() {
                    value.clamp(-1., 1.)
                } else {
                    0.
                });
                offset += step;
            }
            offset -= chunk.len() as f64;
            callback.emit(samples);
        });
        source.connect_with_audio_node(&node).map_err(network)?;
        // The processor writes nothing to the output buffer, so the input
        // is never echoed to the speakers.
        node.connect_with_audio_node(&audio.0.destination())
            .map_err(network)?;
        Ok(Self {
            _audio: audio,
            _tracks: tracks,
            source,
            node,
            _event: event,
        })
    }
}

async fn recognize(
    prefs: Prefs,
    mut input: mpsc::UnboundedReceiver<Vec<f32>>,
    updates: Callback<String>,
) -> Result<String, String> {
    let options = prefs.options();
    if prefs.stream && prefs.service == "local" {
        let ticket = post("/api/auth/websocket-ticket/media", json!({})).await?;
        let origin = window()
            .location()
            .origin()
            .map_err(network)?
            .replacen("http", "ws", 1);
        let url = query(
            &format!("{origin}/ws/voice"),
            &[("wsTicket", s(&ticket, "ticket"))],
        );
        let mut socket = WebSocket::open(&url).map_err(network)?;
        socket
            .send(Message::Text(
                json!({"type":"start","options":options}).to_string(),
            ))
            .await
            .map_err(network)?;
        let (mut writer, mut reader) = socket.split();
        let send = async {
            while let Some(samples) = input.next().await {
                let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                writer.send(Message::Bytes(data)).await.map_err(network)?;
            }
            writer
                .send(Message::Text(json!({"type":"finish"}).to_string()))
                .await
                .map_err(network)?;
            Ok::<_, String>(())
        };
        let recv = async {
            while let Some(event) = reader.next().await {
                if let Message::Text(raw) = event.map_err(network)? {
                    let message: Value = serde_json::from_str(&raw).map_err(network)?;
                    match s(&message, "type") {
                        "update" => updates.emit(format!(
                            "{}{}",
                            s(&message["text"], "committed"),
                            s(&message["text"], "tentative")
                        )),
                        "finished" => return Ok(s(&message, "text").to_owned()),
                        "error" => {
                            return Err("호스트의 음성 모델과 사용 상태를 확인하세요.".into());
                        }
                        _ => {}
                    }
                }
            }
            Err("음성 연결이 종료되었습니다.".into())
        };
        let (_, text) = futures_util::try_join!(send, recv)?;
        Ok(text)
    } else {
        let metadata = serde_json::to_vec(&options).map_err(network)?;
        let mut body = (metadata.len() as u32).to_le_bytes().to_vec();
        body.extend(metadata);
        while let Some(samples) = input.next().await {
            body.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        }
        let path = match prefs.service.as_str() {
            "local" => "/api/voice/transcribe".into(),
            provider @ ("openai" | "openrouter" | "elevenlabs" | "xai") => query(
                &format!("/api/voice/cloud/{provider}/transcribe"),
                &[("model", &prefs.model)],
            ),
            _ => return Err("음성 제공자를 다시 선택하세요.".into()),
        };
        let request = Request::post(&path)
            .header("Content-Type", "application/octet-stream")
            .body(js_sys::Uint8Array::from(body.as_slice()))
            .map_err(network)?;
        let result = decode(request.send().await.map_err(network)?).await?;
        Ok(s(&result, "text").to_owned())
    }
}
fn compose() -> Option<HtmlTextAreaElement> {
    document()
        .query_selector(".compose.owner textarea")
        .ok()??
        .dyn_into()
        .ok()
}
#[derive(Clone)]
struct Draft {
    text: String,
    start: usize,
    end: usize,
}
impl Draft {
    fn current(text: String) -> Self {
        let n = text.encode_utf16().count();
        let start = compose()
            .and_then(|t| t.selection_start().ok().flatten())
            .map_or(n, |i| i as usize);
        let end = compose()
            .and_then(|t| t.selection_end().ok().flatten())
            .map_or(n, |i| i as usize);
        Self {
            text,
            start: start.min(n),
            end: end.min(n).max(start.min(n)),
        }
    }
    fn insert(&self, current: &str, text: &str) -> String {
        let chars: Vec<_> = current.encode_utf16().collect();
        let (a, b) = if current == self.text {
            (self.start, self.end)
        } else {
            (chars.len(), chars.len())
        };
        let mut out = String::from_utf16_lossy(&chars[..a]);
        if out.ends_with(char::is_alphanumeric) && text.starts_with(char::is_alphanumeric) {
            out.push(' ');
        }
        out.push_str(text);
        let rest = String::from_utf16_lossy(&chars[b..]);
        if rest.starts_with(char::is_alphanumeric) && text.ends_with(char::is_alphanumeric) {
            out.push(' ');
        }
        out.push_str(&rest);
        out
    }
}
#[derive(Properties, PartialEq)]
pub(super) struct Props {
    pub draft: String,
    pub edit: Callback<String>,
    pub busy: Callback<bool>,
    pub disabled: bool,
}
struct Pending {
    prefs: Prefs,
    receive: mpsc::UnboundedReceiver<Vec<f32>>,
    _timeout: gloo_timers::callback::Timeout,
}
pub(super) struct Mic {
    pending: Option<Pending>,
    capture: Option<Capture>,
    sender: Option<mpsc::UnboundedSender<Vec<f32>>>,
    abort: Option<AbortHandle>,
    draft: Option<Draft>,
    phase: String,
    text: String,
    samples: usize,
    sequence: u32,
    pressed: Option<f64>,
    listeners: Vec<EventListener>,
}
pub(super) enum Event {
    Toggle,
    Cancel,
    Key(bool),
    Started(u32, Result<Capture, String>),
    Audio(u32, Vec<f32>),
    Update(u32, String),
    Result(u32, Result<String, String>),
}
impl Mic {
    fn clear(&mut self, ctx: &Context<Self>) {
        self.sequence = self.sequence.wrapping_add(1);
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        self.capture = None;
        self.pending = None;
        self.sender = None;
        self.draft = None;
        self.pressed = None;
        self.phase.clear();
        self.text.clear();
        self.samples = 0;
        ctx.props().busy.emit(false);
    }
    fn finish(&mut self, ctx: &Context<Self>) {
        if self.pending.is_some() {
            self.clear(ctx);
            return;
        }
        self.capture = None;
        self.sender = None;
        self.pressed = None;
        self.phase = "받아쓰는 중".into();
    }
    fn start(&mut self, ctx: &Context<Self>) {
        if ctx.props().disabled || self.draft.is_some() {
            return;
        }
        let prefs = Prefs::load();
        if prefs.service != "local"
            && !window()
                .confirm_with_message(&format!("녹음을 {}에 전송해 받아쓸까요?", prefs.service))
                .unwrap_or(false)
        {
            return;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let seq = self.sequence;
        self.phase = "마이크 연결 중".into();
        self.text.clear();
        self.draft = Some(Draft::current(ctx.props().draft.clone()));
        ctx.props().busy.emit(true);
        let frame = ctx.link().callback(move |data| Event::Audio(seq, data));
        ctx.link()
            .send_future(async move { Event::Started(seq, Capture::start(frame).await) });
        let (send, receive) = mpsc::unbounded();
        self.sender = Some(send);
        let timer = ctx.link().clone();
        let timeout = gloo_timers::callback::Timeout::new(30000, move || {
            timer.send_message(Event::Started(
                seq,
                Err("마이크 연결 시간이 초과되었습니다. 브라우저의 권한을 확인해 주세요.".into()),
            ));
        });
        self.pending = Some(Pending {
            prefs,
            receive,
            _timeout: timeout,
        });
    }
    fn connected(&mut self, ctx: &Context<Self>, seq: u32, capture: Capture) {
        let Some(Pending { prefs, receive, .. }) = self.pending.take() else {
            return;
        };
        let Some(draft) = self.draft.clone() else {
            return;
        };
        self.capture = Some(capture);
        self.phase = "녹음 중 · 0초".into();
        let (abort, registration) = AbortHandle::new_pair();
        self.abort = Some(abort);
        let updates = ctx.link().callback(move |text| Event::Update(seq, text));
        let link = ctx.link().clone();
        wasm_bindgen_futures::spawn_local(async move {
            let operation = async {
                let text = recognize(prefs.clone(), receive, updates).await?;
                if text.is_empty() {
                    return Err("소리를 찾지 못했습니다. 다시 녹음해 주세요.".into());
                }
                if prefs.clean {
                    let mut opts = prefs.options();
                    opts["speechPostProcessingPrompt"] =
                        json!({"mode":"default","customInstructions":""});
                    let data = json!({"transcript":text,"options":opts,"draft":{"text":draft.text,"selection":{"start":draft.start,"end":draft.end}}});
                    if let Ok(value) = post("/api/voice/post-process", data).await
                        && let Some(new) = value["text"].as_str()
                    {
                        return Ok(new.to_string());
                    }
                }
                Ok(text)
            };
            if let Ok(result) = Abortable::new(operation, registration).await {
                link.send_message(Event::Result(seq, result));
            }
        });
    }
}

impl Component for Mic {
    type Message = Event;
    type Properties = Props;
    fn create(ctx: &Context<Self>) -> Self {
        let link = ctx.link().clone();
        let cancel = ctx.link().clone();
        let up = ctx.link().clone();
        let listeners = vec![
            EventListener::new_with_options(
                &window(),
                "keydown",
                gloo_events::EventListenerOptions::enable_prevent_default(),
                move |e| {
                    if let Some(key) = e.dyn_ref::<KeyboardEvent>()
                        && !key.repeat()
                        && !keyboard::reserved(key)
                    {
                        if key.key() == "Escape" {
                            link.send_message(Event::Cancel);
                        }
                        if key.key().eq_ignore_ascii_case("d")
                            && (key.meta_key() || key.ctrl_key())
                            && key.shift_key()
                            && document()
                                .query_selector(".settings-dialog,.toolbox")
                                .ok()
                                .flatten()
                                .is_none()
                        {
                            key.prevent_default();
                            link.send_message(Event::Key(true));
                        }
                    }
                },
            ),
            EventListener::new(&window(), "keyup", move |e| {
                if e.dyn_ref::<KeyboardEvent>()
                    .is_some_and(|k| k.key().eq_ignore_ascii_case("d"))
                {
                    up.send_message(Event::Key(false));
                }
            }),
            EventListener::new(&window(), "blur", move |_| {
                cancel.send_message(Event::Cancel)
            }),
        ];
        Self {
            pending: None,
            capture: None,
            sender: None,
            abort: None,
            draft: None,
            phase: String::new(),
            text: String::new(),
            samples: 0,
            sequence: 0,
            pressed: None,
            listeners,
        }
    }
    fn destroy(&mut self, ctx: &Context<Self>) {
        self.listeners.clear();
        self.clear(ctx);
    }
    fn update(&mut self, ctx: &Context<Self>, event: Event) -> bool {
        match event {
            Event::Toggle | Event::Key(true) => {
                if self.sender.is_some() {
                    self.finish(ctx);
                } else {
                    self.start(ctx);
                    if matches!(event, Event::Key(true)) {
                        self.pressed = Some(js_sys::Date::now());
                    }
                }
            }
            Event::Key(false) => {
                let Some(time) = self.pressed.take() else {
                    return false;
                };
                let mode = Prefs::load().mode;
                if self.sender.is_some()
                    && (mode == "hold" || mode == "auto" && js_sys::Date::now() - time >= 300.)
                {
                    self.finish(ctx);
                }
            }
            Event::Cancel => {
                if self.phase.is_empty() {
                    return false;
                }
                self.clear(ctx);
            }
            Event::Started(seq, Ok(capture)) if seq == self.sequence && self.sender.is_some() => {
                self.connected(ctx, seq, capture);
            }
            Event::Audio(seq, mut data) if seq == self.sequence => {
                let Some(send) = &self.sender else {
                    return false;
                };
                let prev = self.samples / 16000;
                data.truncate(LIMIT - self.samples);
                self.samples += data.len();
                if send.unbounded_send(data).is_err() {
                    return false;
                }
                self.phase = format!("녹음 중 · {}초", self.samples / 16000);
                if self.samples >= LIMIT {
                    self.finish(ctx);
                } else if self.samples / 16000 == prev {
                    return false;
                }
            }
            Event::Update(seq, text) if seq == self.sequence => self.text = text,
            Event::Result(seq, Ok(text)) if seq == self.sequence => {
                if let Some(draft) = &self.draft {
                    ctx.props()
                        .edit
                        .emit(draft.insert(&ctx.props().draft, &text));
                }
                self.clear(ctx);
                if let Some(el) = compose() {
                    let _ = el.focus();
                }
            }
            Event::Started(seq, Err(error)) | Event::Result(seq, Err(error))
                if seq == self.sequence =>
            {
                self.clear(ctx);
                self.phase = error;
            }
            _ => return false,
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let recording = self.sender.is_some();
        let title = if recording {
            "녹음 완료"
        } else {
            "받아쓰기"
        };
        html! {<>
            <button type="button" class={classes!("mic",recording.then_some("recording"))}
                aria-label={title} title={title} aria-pressed={recording.to_string()}
                disabled={!recording&&(ctx.props().disabled||self.draft.is_some())} onclick={ctx.link().callback(|_|Event::Toggle)}>
                <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-linecap="round" stroke-width="1.8">
                    if recording{<path d="M5 12l5 5L20 6"/>}
                    else{<rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10v1a7 7 0 0 0 14 0v-1M12 18v4M9 22h6"/>}
                </svg>
            </button>
            if !self.phase.is_empty(){
                <div class="voice-bar" role="status">
                    <strong>{&self.phase}</strong><span class="cut">{&self.text}</span>
                    <button type="button" onclick={ctx.link().callback(|_|Event::Cancel)}>{if self.draft.is_some(){"취소"}else{"닫기"}}</button>
                </div>
            }
        </>}
    }
}
