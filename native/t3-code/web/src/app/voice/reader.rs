use super::*;
use futures_util::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
use pulldown_cmark::{Event as Token, Parser, Tag, TagEnd};
use std::{cell::RefCell, collections::HashMap};
use web_sys::{HtmlAudioElement, SpeechSynthesisUtterance};

// Like upstream's read-aloud button, warm each local voice at most once
// per four minutes per environment (one origin per browser page). Never
// submit text, contact a cloud provider, or download a model here.
const WARM_INTERVAL_MS: f64 = 4. * 60_000.;
type Ready = Shared<LocalBoxFuture<'static, bool>>;
struct Warmup {
    at: f64,
    ready: Ready,
}
thread_local! {
    static WARMUPS: RefCell<HashMap<String, Warmup>> = RefCell::default();
}

fn warm_local(prefs: &Prefs) {
    if prefs.speaker != "local" || prefs.speech_model.is_empty() {
        return;
    }
    WARMUPS.with_borrow_mut(|jobs| {
        let now = js_sys::Date::now();
        jobs.retain(|_, job| match job.ready.peek() {
            None => true,
            Some(ok) => *ok && (0. ..WARM_INTERVAL_MS).contains(&(now - job.at)),
        });
        jobs.entry(prefs.speech_model.clone()).or_insert_with(|| {
            let model = prefs.speech_model.clone();
            let ready = async move {
                post("/api/voice/synthesis/local/prepare", json!({"model":model}))
                    .await
                    .is_ok()
            }
            .boxed_local()
            .shared();
            let task = ready.clone();
            wasm_bindgen_futures::spawn_local(async move {
                task.await;
            });
            Warmup { at: now, ready }
        });
    });
}

// The host uses try_lock for voice engines. Racing a cold prepare with
// stream creation would fail playback rather than queue behind the load.
async fn wait_for_warmup(prefs: &Prefs) {
    if prefs.speaker != "local" {
        return;
    }
    let task =
        WARMUPS.with_borrow(|jobs| jobs.get(&prefs.speech_model).map(|job| job.ready.clone()));
    if let Some(task) = task {
        // Best effort: the normal stream request still reports actual errors.
        task.await;
    }
}

fn plain(input: &str, skip: bool) -> String {
    let mut text = String::new();
    let mut hide = false;
    for event in Parser::new(input) {
        match event {
            Token::Start(Tag::CodeBlock(_)) => hide = skip,
            Token::End(TagEnd::CodeBlock) => {
                hide = false;
                text.push('\n');
            }
            Token::Text(t) | Token::Code(t) if !hide => text.push_str(&t),
            Token::SoftBreak
            | Token::HardBreak
            | Token::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_)) => text.push('\n'),
            _ => {}
        }
    }
    String::from_utf16_lossy(&text.trim().encode_utf16().take(32000).collect::<Vec<_>>())
}
#[derive(Properties, PartialEq)]
pub(in crate::app) struct Props {
    pub text: String,
}
pub(in crate::app) struct Read {
    word: String,
    phase: String,
    abort: Option<AbortHandle>,
    speech: Option<SpeechSynthesisUtterance>,
    url: Option<String>,
    player: NodeRef,
    listeners: Vec<EventListener>,
    timings: Vec<(f64, String)>,
    generation: u32,
}
pub(in crate::app) enum Msg {
    Start,
    Stop,
    Playing(u32, String),
    Error(u32, String),
    Words(u32, Vec<(f64, String)>),
    Tick,
    Finished(u32),
}
impl Read {
    fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.listeners.clear();
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        if self.speech.take().is_some()
            && let Ok(speech) = window().speech_synthesis()
        {
            speech.cancel();
        }
        if let Some(player) = self.player.cast::<HtmlAudioElement>() {
            let _ = player.pause();
            player.remove_attribute("src").ok();
            player.load();
        }
        self.phase.clear();
        self.url = None;
        self.word.clear();
        self.timings.clear();
    }
    fn read(&mut self, ctx: &Context<Self>) -> Result<(), String> {
        let prefs = Prefs::load();
        let text = plain(&ctx.props().text, prefs.skip_code);
        if text.is_empty() {
            return Err("읽을 텍스트가 없습니다.".into());
        }
        if prefs.speaker == "off" {
            return Err("설정에서 읽어주기를 켜세요.".into());
        }
        let seq = self.generation;
        if prefs.speaker == "system" {
            let engine = window()
                .speech_synthesis()
                .map_err(|_| "브라우저가 읽어주기를 지원하지 않습니다.")?;
            let speech = SpeechSynthesisUtterance::new_with_text(&text).map_err(network)?;
            if prefs.language != "auto" {
                speech.set_lang(&prefs.language);
            }
            speech.set_rate(prefs.speed as f32);
            for event in ["end", "error"] {
                let done = ctx.link().clone();
                self.listeners
                    .push(EventListener::new(&speech, event, move |_| {
                        done.send_message(Msg::Finished(seq))
                    }));
            }
            engine.cancel();
            engine.speak(&speech);
            self.speech = Some(speech);
            return Ok(());
        }
        if !matches!(
            prefs.speaker.as_str(),
            "local" | "xai" | "openrouter" | "elevenlabs"
        ) {
            return Err("음성 제공자를 다시 선택하세요.".into());
        }
        self.phase = "음성 준비 중".into();
        let (abort, registration) = AbortHandle::new_pair();
        self.abort = Some(abort);
        let link = ctx.link().clone();
        wasm_bindgen_futures::spawn_local(async move {
            let render = async {
                wait_for_warmup(&prefs).await;
                let path = format!("/api/voice/synthesis/{}/stream", prefs.speaker);
                let result = post(
                    &path,
                    json!({"text":text,"speed":prefs.speed,"language":prefs.language,
                    "model":prefs.speech_model,"voice":prefs.voice}),
                )
                .await?;
                let token = s(&result, "token");
                if token.is_empty() {
                    return Err("읽어주기를 실행하지 못했습니다.".to_string());
                }
                link.send_message(Msg::Playing(
                    seq,
                    query("/api/voice/synthesis/audio", &[("token", token)]),
                ));
                let units: Vec<_> = text.encode_utf16().collect();
                let mut after = 0;
                loop {
                    let result = post(
                        "/api/voice/synthesis/timings",
                        json!({"token":token,"after":after}),
                    )
                    .await?;
                    let items = rows(&result, "words");
                    after += items.len();
                    if !items.is_empty() {
                        let words = items
                            .iter()
                            .filter_map(|word| {
                                let a = word["start"].as_u64()? as usize;
                                let b = word["end"].as_u64()? as usize;
                                Some((
                                    word["startSeconds"].as_f64()?,
                                    String::from_utf16_lossy(units.get(a..b)?),
                                ))
                            })
                            .collect();
                        link.send_message(Msg::Words(seq, words));
                    }
                    if result["done"] == true {
                        break;
                    }
                    gloo_timers::future::TimeoutFuture::new(100).await;
                }
                Ok(())
            };
            if let Ok(Err(msg)) = Abortable::new(render, registration).await {
                link.send_message(Msg::Error(seq, msg));
            }
        });
        Ok(())
    }
}
impl Component for Read {
    type Message = Msg;
    type Properties = Props;
    fn create(_: &Context<Self>) -> Self {
        warm_local(&Prefs::load());
        Self {
            word: String::new(),
            phase: String::new(),
            abort: None,
            speech: None,
            url: None,
            player: NodeRef::default(),
            listeners: vec![],
            timings: vec![],
            generation: 0,
        }
    }
    fn destroy(&mut self, _: &Context<Self>) {
        self.stop();
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Start => {
                self.stop();
                if let Err(e) = self.read(ctx) {
                    self.phase = e;
                }
            }
            Msg::Stop => self.stop(),
            Msg::Playing(seq, url) if seq == self.generation => {
                self.url = Some(url);
                self.phase.clear();
            }
            Msg::Error(seq, e) if seq == self.generation => {
                self.stop();
                self.phase = e;
            }
            Msg::Finished(seq) if seq == self.generation => self.stop(),
            Msg::Words(seq, words) if seq == self.generation => self.timings.extend(words),
            Msg::Tick => {
                if let Some(player) = self.player.cast::<HtmlAudioElement>() {
                    let prefs = Prefs::load();
                    let speed = if prefs.speaker == "xai"
                        || prefs.speaker == "local" && prefs.speech_model == "kokoro-82m"
                    {
                        1.
                    } else {
                        prefs.speed
                    };
                    if (player.playback_rate() - speed).abs() > 0.01 {
                        player.set_playback_rate(speed);
                    }
                    let idx = self
                        .timings
                        .partition_point(|w| w.0 <= player.current_time());
                    self.word = self
                        .timings
                        .get(idx.saturating_sub(1))
                        .map(|w| w.1.clone())
                        .unwrap_or_default();
                }
            }
            _ => return false,
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let active = self.speech.is_some() || self.abort.is_some();
        let seq = self.generation;
        html! {<>
            <button class="subtle speak" data-active={active.to_string()} onclick={ctx.link().callback(move|_|if active{Msg::Stop}else{Msg::Start})}>{if active{"중지"}else{"읽기"}}</button>
            if let Some(src)=&self.url{
                <audio src={src.clone()} controls=true autoplay=true ref={self.player.clone()} ontimeupdate={ctx.link().callback(|_|Msg::Tick)}
                    onended={ctx.link().callback(move|_|Msg::Finished(seq))}
                    onerror={ctx.link().callback(move|_|Msg::Error(seq,"음성 재생에 실패했습니다.".into()))}/>
                <span class="spoken">{&self.word}</span>
            }
            if !self.phase.is_empty(){<small>{&self.phase}</small>}
        </>}
    }
}
