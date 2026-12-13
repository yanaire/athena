use crate::{
    app::{App, rows, s},
    locale::{message, tr},
    theme::*,
};
use anyhow::{Context as _, Result, ensure};
use egui::{Context, Key, Ui};
use serde_json::{Value, json};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

mod audio;
mod options;
use options::Manager;

#[derive(serde::Serialize, serde::Deserialize, Clone)]
#[serde(default)]
pub struct Preferences {
    service: String,
    remote_model: String,
    language: String,
    mode: String,
    devices: Vec<String>,
    translate: bool,
    stream: bool,
    filter: bool,
    fillers: bool,
    dictionary: String,
    cleanup: bool,
    instructions: String,
    correction: String,
    pub(crate) speaker: String,
    model: String,
    voice: String,
    speed: f32,
    skip_code: bool,
    background: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            service: "local".into(),
            remote_model: "openai/whisper-large-v3-turbo".into(),
            language: "auto".into(),
            mode: "auto".into(),
            devices: vec![],
            translate: false,
            stream: true,
            filter: true,
            fillers: true,
            dictionary: String::new(),
            cleanup: false,
            instructions: String::new(),
            correction: String::new(),
            speaker: "system".into(),
            model: "kokoro-82m".into(),
            voice: String::new(),
            speed: 1.,
            skip_code: true,
            background: true,
        }
    }
}
fn dictionary(input: &str) -> Vec<Value> {
    input.lines().filter_map(|line|{
        let (term,aliases)=line.split_once('=').unwrap_or((line,""));
        let term=term.trim();
        (!term.is_empty()).then(||json!({"term":term,"aliases":aliases.split(',').map(str::trim).filter(|v|!v.is_empty()).collect::<Vec<_>>()}))
    }).collect()
}
impl Preferences {
    fn options(&self, settings: &Value) -> Value {
        let mut words = dictionary(&self.dictionary);
        words.extend_from_slice(rows(settings, "speechProjectCustomWords"));
        json!({"speechLanguage":self.language,"speechCustomWords":words,"speechTranslateToEnglish":self.translate,
            "speechRemoveFillerWords":self.fillers,"speechSilenceFiltering":self.filter,
            "speechCorrectionWord":self.correction})
    }
}

#[derive(Default)]
pub struct Voice {
    recording: Option<Recording>,
    reading: Option<Reading>,
    manager: Manager,
    key: Option<(Key, Instant)>,
    selection: Option<(usize, usize)>,
    new_cursor: Option<usize>,
    pending: Option<CloudPrompt>,
    prompt_id: u64,
    error: Option<String>,
}

// This describes a warning, never a saved grant. Do not retain draft text or keys here.
#[derive(PartialEq)]
struct CloudPrompt {
    provider: String,
    model: String,
    environment: String,
    project: String,
    thread: String,
    generation: u64,
    clock: (i64, u64),
}
struct Recording {
    start: Instant,
    mic: Option<audio::Microphone>,
    live: RecordingPreview,
    events: mpsc::Receiver<State>,
    task: tokio::task::JoinHandle<()>,
    text: String,
    selection: (usize, usize),
    thread: String,
    #[cfg(feature = "smoke")]
    simulated: Option<(f32, tokio::sync::mpsc::Sender<audio::AudioBlock>)>,
}
impl Drop for Recording {
    fn drop(&mut self) {
        self.task.abort();
    }
}
// Never infer a status from a provider's transcript, even if the text matches a label.
enum RecordingPreview {
    Transcript(String),
    Cleaning,
}
impl RecordingPreview {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Transcript(text) if text.is_empty())
    }
    fn text(&self) -> &str {
        match self {
            Self::Transcript(text) => text,
            Self::Cleaning => tr("Cleaning up…", "문장 다듬는 중…"),
        }
    }
}
enum State {
    Preview(String),
    Clean,
    Done(String),
    Failed(String),
}
struct Reading {
    id: String,
    output: Option<audio::Speaker>,
    events: mpsc::Receiver<Playback>,
    task: tokio::task::JoinHandle<()>,
    words: Vec<(f64, String)>,
    duration: f64,
    done: bool,
}
impl Drop for Reading {
    fn drop(&mut self) {
        self.task.abort();
    }
}
enum Playback {
    Samples(Vec<f32>, Vec<(f64, String)>),
    Done,
    Failed(String),
}

fn clean_text(input: &str, skip: bool) -> String {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut omit = false;
    for event in Parser::new(input) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => omit = skip,
            Event::End(TagEnd::CodeBlock) => {
                omit = false;
                out.push('\n');
            }
            Event::Text(text) | Event::Code(text) if !omit => out.push_str(&text),
            Event::HardBreak
            | Event::SoftBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item) => out.push('\n'),
            _ => {}
        }
    }
    String::from_utf16_lossy(&out.trim().encode_utf16().take(32000).collect::<Vec<_>>())
}
fn insertion(original: &str, range: (usize, usize), spoken: &str) -> (String, usize) {
    let char_at = |i| {
        original
            .char_indices()
            .nth(i)
            .map_or(original.len(), |(b, _)| b)
    };
    let (a, b) = (char_at(range.0), char_at(range.1));
    let mut text = original[..a].to_owned();
    if text.ends_with(char::is_alphanumeric) && spoken.starts_with(char::is_alphanumeric) {
        text.push(' ');
    }
    text.push_str(spoken);
    let cursor = text.chars().count();
    if original[b..].starts_with(char::is_alphanumeric) && spoken.ends_with(char::is_alphanumeric) {
        text.push(' ');
    }
    text.push_str(&original[b..]);
    (text, cursor)
}

async fn dictate(
    api: t3_server::Workspace,
    prefs: Preferences,
    mut opts: Value,
    draft: Value,
    mut rx: tokio::sync::mpsc::Receiver<audio::AudioBlock>,
    emit: impl Fn(State),
) -> Result<String> {
    let mut stream = if prefs.service == "local" && prefs.stream {
        Some(api.begin_dictation(opts.clone()).await?)
    } else {
        None
    };
    let mut pcm = Vec::new();
    let mut next = 0;
    while let Some(block) = rx.recv().await {
        let block = block.map_err(anyhow::Error::msg)?;
        let n = block.len().min(16000 * 300 - pcm.len());
        pcm.extend_from_slice(&block[..n]);
        if let Some(worker) = stream.as_mut() {
            while pcm.len() - next >= 6400 {
                let reply = worker.feed(&pcm[next..next + 6400]).await?;
                if let Some(update) = reply {
                    let text = &update["text"];
                    emit(State::Preview(format!(
                        "{}{}",
                        s(text, "committed"),
                        s(text, "tentative")
                    )));
                }
                next += 6400;
            }
        }
        if pcm.len() >= 16000 * 300 {
            break;
        }
    }
    ensure!(pcm.len() >= 1600, "녹음 시간이 너무 짧습니다.");
    let transcript = if let Some(mut worker) = stream {
        if pcm.len() > next {
            worker.feed(&pcm[next..]).await?;
        }
        worker.finish().await?
    } else {
        api.dictate(&prefs.service, &prefs.remote_model, &opts, &pcm)
            .await?
    };
    if !prefs.cleanup || transcript.is_empty() {
        return Ok(transcript);
    }
    emit(State::Clean);
    opts["speechPostProcessingPrompt"] = json!({"mode":if prefs.instructions.trim().is_empty(){"default"}else{"custom"},"customInstructions":prefs.instructions});
    match api
        .voice(
            "post-process",
            json!({"transcript":transcript,"draft":draft,"options":opts}),
        )
        .await
    {
        Ok(result) => Ok(s(&result, "text").to_owned()),
        Err(_) => Ok(transcript),
    }
}

async fn system_speech(text: &str, speed: f32) -> Result<()> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let mut command = if cfg!(target_os = "macos") {
        let mut c = tokio::process::Command::new("/usr/bin/say");
        c.args(["-r", &format!("{}", (183. * speed) as u32)]);
        c
    } else {
        let mut c = tokio::process::Command::new("espeak-ng");
        c.args(["-s", &format!("{}", (175. * speed) as u32), "--stdin"]);
        c
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context(
            "시스템 음성 출력을 실행할 수 없습니다. 음성 설정에서 다른 제공자를 선택하세요.",
        )?;
    let mut input = child.stdin.take().unwrap();
    input.write_all(text.as_bytes()).await?;
    drop(input);
    ensure!(
        child.wait().await?.success(),
        "시스템 음성 출력에 실패했습니다."
    );
    Ok(())
}

impl Voice {
    pub fn leave_thread(&mut self) {
        self.recording = None;
        self.key = None;
        self.selection = None;
        self.new_cursor = None;
        self.pending = None;
        self.error = None;
        self.reading = None;
    }
    // Only the explicit click on this prompt can authorize this invocation.
    // Consume the prompt even if the target changed; old releases cannot consume a newer one.
    fn cloud_gate(&mut self, current: Option<CloudPrompt>, confirm: Option<u64>) -> bool {
        if let Some(id) = confirm {
            return self.prompt_id == id
                && self
                    .pending
                    .take()
                    .is_some_and(|shown| Some(shown) == current);
        }
        if self.pending.is_none() && current.is_some() {
            self.prompt_id = self.prompt_id.wrapping_add(1);
            self.pending = current;
        }
        false
    }

    fn confirm_cloud(&mut self, ui: &mut Ui) -> Option<u64> {
        let provider = &self.pending.as_ref()?.provider;
        let (start, cancel) = ui
            .push_id(("voice-consent", self.prompt_id), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(message!(
                        "Your recording will be sent to {provider} for transcription.",
                        "녹음을 {provider}에 보내 받아씁니다."
                    ));
                    let start = ui.button(tr("Start recording", "녹음 시작")).clicked();
                    let cancel = ui.button(tr("Cancel", "취소")).clicked();
                    (start, cancel)
                })
                .inner
            })
            .inner;
        if cancel {
            self.pending = None;
            return None;
        }
        start.then_some(self.prompt_id)
    }

    fn fail(&mut self, why: impl ToString) {
        self.error = Some(why.to_string());
    }
    pub fn busy(&self) -> bool {
        self.recording.is_some() || self.pending.is_some()
    }
    pub fn selected(&mut self, output: &mut egui::text_edit::TextEditOutput) {
        if let Some(index) = self.new_cursor.take() {
            let cursor = egui::text::CCursor::new(index);
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            output
                .state
                .clone()
                .store(&output.response.ctx, output.response.id);
        }
        if output.response.has_focus()
            && let Some(range) = output.cursor_range
        {
            let [a, b] = range.sorted_cursors();
            self.selection = Some((a.index, b.index));
        }
    }
}
impl App {
    pub fn shortcut_voice(&mut self, ctx: &Context, key: Option<Key>) {
        if self.voice.key.is_some() {
            return;
        }
        if self.voice.recording.is_some() {
            self.end_voice();
            return;
        }
        if self.detail["thread"]["archivedAt"].is_string()
            || rows(&self.detail, "runtimeRequests")
                .iter()
                .any(|q| q["status"] == "pending")
        {
            return;
        }
        let Some(status) = self.voice.manager.status.as_object() else {
            self.voice
                .manager
                .request(&self.jobs, ctx, "status", json!({}));
            if self.settings.prefs.voice.service == "local" {
                self.open_settings(12);
                return;
            }
            self.start_mic(ctx, key, None);
            return;
        };
        if self.settings.prefs.voice.service == "local"
            && status.get("state").is_none_or(|v| v == "missing-model")
        {
            self.open_settings(12);
            return;
        }
        self.start_mic(ctx, key, None);
    }
    fn cloud_prompt(&self) -> Option<CloudPrompt> {
        let prefs = &self.settings.prefs.voice;
        if prefs.service == "local"
            || prefs.service.trim().is_empty()
            || self.composer_covered()
            || self.permission_pending()
        {
            return None;
        }
        let target = self.command_target()?;
        target.resolve()?;
        if crate::chat::prompt_pending(target.row, target.detail) {
            return None;
        }
        Some(CloudPrompt {
            provider: prefs.service.clone(),
            model: prefs.remote_model.clone(),
            environment: target.env.into(),
            project: target.project.into(),
            thread: target.thread.into(),
            generation: target.generation,
            clock: self.jobs.provider_clock(),
        })
    }

    fn expire_cloud_prompt(&mut self) {
        if self.voice.pending.is_some() && self.voice.pending != self.cloud_prompt() {
            self.voice.pending = None;
        }
    }

    fn start_mic(&mut self, ctx: &Context, key: Option<Key>, confirm: Option<u64>) {
        if confirm.is_some() || self.settings.prefs.voice.service != "local" {
            let current = self.cloud_prompt();
            if !self.voice.cloud_gate(current, confirm) {
                return;
            }
        } else if self.voice.pending.is_some() {
            return;
        }
        let prefs = self.settings.prefs.voice.clone();
        self.voice.reading = None;
        let (tx, rx) = tokio::sync::mpsc::channel(1600);
        let mic = match audio::start(&prefs.devices, tx) {
            Ok(mic) => mic,
            Err(e) => {
                self.voice.fail(e);
                return;
            }
        };
        self.voice.key = key.map(|v| (v, Instant::now()));
        self.listen(ctx, prefs, Some(mic), rx);
    }
    fn listen(
        &mut self,
        ctx: &Context,
        prefs: Preferences,
        mic: Option<audio::Microphone>,
        rx: tokio::sync::mpsc::Receiver<audio::AudioBlock>,
    ) {
        let opts = prefs.options(&self.config["settings"]);
        let api = self.jobs.workspace.clone();
        let (tx, events) = mpsc::channel();
        let text = self.draft.text.clone();
        let end = text.chars().count();
        let selection = self
            .voice
            .selection
            .filter(|(a, b)| a <= b && *b <= end)
            .unwrap_or((end, end));
        let offset = |i| text.chars().take(i).map(char::len_utf16).sum::<usize>();
        let draft = json!({"text":text,"selection":{"start":offset(selection.0),"end":offset(selection.1)}});
        let ctx = ctx.clone();
        let task = self.jobs.runtime.spawn(async move {
            let emit = |event| {
                let _ = tx.send(event);
                ctx.request_repaint();
            };
            let result = dictate(api, prefs, opts, draft, rx, emit).await;
            emit(match result {
                Ok(text) => State::Done(text),
                Err(e) => State::Failed(e.to_string()),
            });
        });
        self.voice.error = None;
        self.voice.recording = Some(Recording {
            start: Instant::now(),
            mic,
            live: RecordingPreview::Transcript(String::new()),
            events,
            task,
            text,
            selection,
            thread: self.thread.clone(),
            #[cfg(feature = "smoke")]
            simulated: None,
        });
    }
    fn end_voice(&mut self) {
        self.voice.key = None;
        if let Some(state) = &mut self.voice.recording {
            state.mic = None;
        }
    }
    fn start_reading(&mut self, ctx: &Context, id: String, source: String) {
        if self.voice.reading.take().is_some_and(|p| p.id == id) {
            return;
        }
        if self.voice.busy() {
            return;
        }
        let prefs = self.settings.prefs.voice.clone();
        if prefs.speaker == "off" {
            self.open_settings(12);
            self.voice.manager.tab = 1;
            return;
        }
        let text = clean_text(&source, prefs.skip_code);
        if text.is_empty() {
            self.voice.fail("읽을 본문이 없습니다.");
            return;
        }
        let sys = prefs.speaker == "system";
        let output = if sys {
            None
        } else {
            let remote_speed = prefs.speaker == "xai"
                || prefs.speaker == "local"
                    && rows(&self.voice.manager.local, "models")
                        .iter()
                        .any(|m| m["id"] == prefs.model && m["speedAppliedByProvider"] == true);
            match audio::Speaker::new(if remote_speed { 1. } else { prefs.speed }) {
                Ok(player) => Some(player),
                Err(e) => {
                    self.voice.fail(e);
                    return;
                }
            }
        };
        self.voice.error = None;
        let (tx, events) = mpsc::channel();
        let api = self.jobs.workspace.clone();
        let ctx = ctx.clone();
        let task=self.jobs.runtime.spawn(async move{
            let operation=async{
                if sys{return system_speech(&text,prefs.speed).await;}
                let doc:Vec<_>=text.encode_utf16().collect();
                let input=json!({"model":prefs.model,"voice":prefs.voice,"text":text,"speed":prefs.speed,"language":prefs.language});
                let (send,mut receive)=tokio::sync::mpsc::channel(2);
                let feed=async{
                    while let Some((block,words))=receive.recv().await{
                        let words:Vec<Value>=words;
                        let timed=words.into_iter().filter_map(|item|{
                            let from=item["start"].as_u64()? as usize;
                            let to=item["end"].as_u64()? as usize;
                            Some((item["startSeconds"].as_f64()?,String::from_utf16_lossy(doc.get(from..to)?)))
                        }).collect();
                        tx.send(Playback::Samples(block,timed)).map_err(|_|anyhow::anyhow!("중지됨"))?;
                        ctx.request_repaint();
                    }
                    Ok::<_,anyhow::Error>(())
                };
                tokio::try_join!(api.read_aloud(&prefs.speaker,&input,send),feed)?;
                Ok(())
            };
            let _=tx.send(match operation.await{Ok(())=>Playback::Done,Err(e)=>Playback::Failed(e.to_string())});
            ctx.request_repaint();
        });
        self.voice.reading = Some(Reading {
            id,
            task,
            events,
            output,
            words: vec![],
            duration: 0.,
            done: false,
        });
    }

    pub fn voice_tick(&mut self, ctx: &Context) {
        // Also expire the prompt while the composer is not mounted.
        self.expire_cloud_prompt();
        self.voice.manager.tick(
            &self.jobs,
            ctx,
            self.settings.visible && self.settings.tab == 12,
        );
        let mut stop = false;
        if self.voice.recording.is_some() {
            ctx.request_repaint_after(Duration::from_millis(45));
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
                || !ctx.input(|i| i.focused)
            {
                self.voice.recording = None;
                self.voice.key = None;
            } else if let Some((key, time)) = self.voice.key
                && ctx.input(|i| i.key_released(key))
            {
                self.voice.key = None;
                let mode = &self.settings.prefs.voice.mode;
                stop = mode == "hold"
                    || mode == "auto" && time.elapsed() >= Duration::from_millis(300);
            }
        }
        if let Some(recording) = &mut self.voice.recording {
            let mut done = false;
            stop |= recording.start.elapsed().as_secs() >= 300;
            if recording.mic.as_ref().is_some_and(|mic| mic.lost()) {
                self.voice.error =
                    Some("입력 장치에서 소리를 받지 못했습니다. 다시 시도하세요.".into());
                done = true;
            } else {
                for event in recording.events.try_iter() {
                    match event {
                        State::Preview(text) => recording.live = RecordingPreview::Transcript(text),
                        State::Clean => recording.live = RecordingPreview::Cleaning,
                        State::Failed(msg) => {
                            self.voice.error = Some(msg);
                            done = true;
                        }
                        State::Done(text) => {
                            if recording.thread == self.thread {
                                if text.is_empty() {
                                    self.voice.error =
                                        Some("녹음에서 음성을 찾지 못했습니다.".into());
                                } else {
                                    let end = self.draft.text.chars().count();
                                    let range = if recording.text == self.draft.text {
                                        recording.selection
                                    } else {
                                        (end, end)
                                    };
                                    let (value, cursor) = insertion(&self.draft.text, range, &text);
                                    self.draft.text = value;
                                    self.voice.new_cursor = Some(cursor);
                                    self.focus = true;
                                }
                            }
                            done = true;
                        }
                    }
                }
            }
            if done {
                self.voice.recording = None;
                self.voice.key = None;
            }
            if stop {
                self.end_voice();
            }
        }
        if let Some(reading) = &mut self.voice.reading {
            let mut stop = !self.settings.prefs.voice.background && !ctx.input(|i| i.focused);
            for event in reading.events.try_iter() {
                match event {
                    Playback::Samples(pcm, words) => {
                        if let Some(speaker) = &reading.output {
                            let sec = reading.duration;
                            reading
                                .words
                                .extend(words.into_iter().map(|(t, s)| (t + sec, s)));
                            reading.duration += pcm.len() as f64 / 24000.;
                            if let Err(e) = speaker.extend(pcm) {
                                self.voice.error = Some(e.to_string());
                                stop = true;
                            }
                        }
                    }
                    Playback::Done => reading.done = true,
                    Playback::Failed(e) => {
                        self.voice.error = Some(e);
                        stop = true;
                    }
                }
            }
            if let Some(player) = &reading.output {
                let (time, total, _, error) = player.progress();
                stop |= error || reading.done && time >= total;
                ctx.request_repaint_after(Duration::from_millis(60));
            } else {
                stop |= reading.done;
            }
            if stop {
                self.voice.reading = None;
            }
        }
    }

    pub fn voice_button(&mut self, ui: &mut Ui) {
        let active = self.voice.recording.is_some();
        let hint = if active {
            tr("Finish voice input", "녹음 끝내기")
        } else {
            tr(
                "Start voice input · Change the shortcut in Keyboard shortcuts",
                "받아쓰기 · 단축키 설정에서 변경할 수 있습니다",
            )
        };
        let response =
            button(ui, if active { Icon::Stop } else { Icon::Mic }, "", active).on_hover_text(hint);
        if response.clicked() {
            self.shortcut_voice(ui.ctx(), None);
        }
        response.context_menu(|ui| {
            if ui.button(tr("Voice settings", "음성 설정")).clicked() {
                ui.close();
                self.open_settings(12);
            }
        });
    }
    pub fn voice_controls(&mut self, ui: &mut Ui) {
        self.expire_cloud_prompt();
        if let Some(id) = self.voice.confirm_cloud(ui) {
            self.start_mic(ui.ctx(), None, Some(id));
        }
        if let Some(why) = self.voice.error.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(error_color(), why);
                if ui.link(tr("Voice settings", "음성 설정")).clicked() {
                    self.open_settings(12);
                    self.voice.error = None;
                }
                if button(ui, Icon::Close, "", false).clicked() {
                    self.voice.error = None;
                }
            });
        }
        let mut stop = false;
        let mut discard = false;
        if let Some(state) = &self.voice.recording {
            ui.horizontal_wrapped(|ui| {
                #[allow(unused_mut)]
                let mut level = state.mic.as_ref().map(|mic| mic.level());
                #[cfg(feature = "smoke")]
                if let Some((value, _)) = &state.simulated {
                    level = Some(*value);
                }
                if let Some(level) = level {
                    let time = state.start.elapsed().as_secs();
                    chip(
                        ui,
                        &message!(
                            "Recording  {}:{:02}",
                            "녹음 중  {}:{:02}",
                            time / 60,
                            time % 60
                        ),
                        error_color(),
                    );
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(76., 20.), egui::Sense::hover());
                    for i in 0..15 {
                        let v = ((i as f32 * 2.4 + time as f32).sin() * 0.3 + 0.7)
                            * (level * 7.).clamp(0., 1.);
                        let rect = egui::Rect::from_center_size(
                            egui::pos2(rect.left() + i as f32 * 5. + 2., rect.center().y),
                            egui::vec2(2.7, 3. + v * 17.),
                        );
                        ui.painter().rect_filled(
                            rect,
                            1.4,
                            if (i as f32) < level.sqrt() * 32. {
                                accent()
                            } else {
                                border()
                            },
                        );
                    }
                    if button(ui, Icon::Check, tr("Finish", "완료"), true).clicked() {
                        stop = true;
                    }
                } else {
                    ui.spinner();
                    caption(ui, tr("Transcribing…", "받아쓰는 중"));
                }
                if button(ui, Icon::Close, tr("Cancel", "취소"), false).clicked() {
                    discard = true;
                }
            });
            if !state.live.is_empty() {
                let live = state.live.text();
                let latest = live
                    .char_indices()
                    .rev()
                    .nth(118)
                    .map(|v| &live[v.0..])
                    .unwrap_or(live);
                caption(ui, latest);
            }
        }
        if discard {
            self.voice.recording = None;
            self.voice.key = None;
        } else if stop {
            self.end_voice();
        }
        let mut dismiss = false;
        if let Some(reading) = &self.voice.reading {
            ui.horizontal_wrapped(|ui| {
                if let Some(speaker) = &reading.output {
                    let (mut time, total, paused, _) = speaker.progress();
                    if ui
                        .button(if paused {
                            tr("Resume", "계속")
                        } else {
                            tr("Pause", "일시 정지")
                        })
                        .clicked()
                    {
                        speaker.pause(!paused);
                    }
                    if ui.button(tr("−5s", "−5초")).clicked() {
                        speaker.seek(time - 5.);
                    }
                    if ui
                        .add(egui::Slider::new(&mut time, 0.0..=total.max(0.1)).show_value(false))
                        .changed()
                    {
                        speaker.seek(time);
                    }
                    if ui.button(tr("+5s", "+5초")).clicked() {
                        speaker.seek(time + 5.);
                    }
                    let index = reading.words.partition_point(|w| w.0 <= time);
                    if let Some((_, word)) = reading.words.get(index.saturating_sub(1)) {
                        chip(ui, &word.chars().take(25).collect::<String>(), accent());
                    }
                    if !reading.done && time >= total {
                        ui.spinner();
                    }
                } else {
                    chip(
                        ui,
                        tr(
                            "Reading aloud with the system voice",
                            "시스템 음성으로 읽는 중",
                        ),
                        accent(),
                    );
                }
                if button(ui, Icon::Stop, tr("Stop", "중지"), true).clicked() {
                    dismiss = true;
                }
            });
        }
        if dismiss {
            self.voice.reading = None;
        }
    }
    pub fn reading(&self, id: &str) -> bool {
        self.voice.reading.as_ref().is_some_and(|v| v.id == id)
    }
    pub fn read_message(&mut self, ctx: &Context, id: String, text: String) {
        self.start_reading(ctx, id, text);
    }
}

#[cfg(feature = "smoke")]
impl App {
    pub(crate) fn voice_smoke(&mut self, ctx: &Context, stage: usize) -> bool {
        let present = std::env::var_os("T3_VOICE_CACHE")
            .map(std::path::PathBuf::from)
            .filter(|dir| dir.join("phrase.raw").is_file());
        match stage {
            62 => {
                self.guest = Default::default();
                self.open_settings(12);
                self.settings.prefs.voice.language = "en".into();
                self.settings.prefs.voice.dictionary =
                    "T3 Code = tee three code\nRust = 러스트".into();
                if present.is_some() {
                    self.voice.manager.request(
                        &self.jobs,
                        ctx,
                        "models/download",
                        json!({"modelId":"handy-computer/whisper-tiny-gguf"}),
                    );
                }
            }
            63 => {
                self.voice.manager.tab = 2;
                if present.is_some() {
                    self.voice.manager.request(
                        &self.jobs,
                        ctx,
                        "models/select",
                        json!({"modelId":"handy-computer/whisper-tiny-gguf"}),
                    );
                }
            }
            64 => {
                self.voice.manager.tab = 1;
                self.settings.prefs.voice.speaker = "local".into();
                if present.is_some() {
                    self.voice.manager.request(
                        &self.jobs,
                        ctx,
                        "acceleration",
                        json!({"acceleration":"cpu"}),
                    );
                }
            }
            65 => {
                let Some(dir) = present else { return false };
                self.settings.visible = false;
                self.settings.prefs.voice.speaker = "system".into();
                self.draft.text.clear();
                self.hidden = true;
                self.tools.panel = crate::panels::Panel::None;
                let data = std::fs::read(dir.join("phrase.raw")).unwrap();
                let (tx, rx) = tokio::sync::mpsc::channel(128);
                let audio: Vec<_> = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect();
                let level = audio.iter().copied().fold(0f32, f32::max);
                for samples in audio.chunks(3200) {
                    tx.try_send(Ok(samples.to_vec())).unwrap();
                }
                self.listen(ctx, self.settings.prefs.voice.clone(), None, rx);
                self.voice.recording.as_mut().unwrap().simulated = Some((level, tx));
            }
            66 => {
                if let Some(state) = self.voice.recording.as_mut() {
                    state.simulated = None;
                }
            }
            _ => {}
        }
        true
    }
    pub(crate) fn voice_smoke_ready(&self, stage: usize) -> bool {
        if let Some(message) = &self.voice.error {
            panic!("Voice smoke failed: {message}");
        }
        if stage == 66 && self.voice.recording.is_none() {
            assert!(self.draft.text.to_lowercase().contains("fox"));
        }
        if stage == 65 {
            return self
                .voice
                .recording
                .as_ref()
                .is_some_and(|r| !r.live.is_empty());
        }
        self.voice.manager.idle() && (stage != 66 || self.voice.recording.is_none())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    mod consent;
    #[test]
    fn replace_only_selected_unicode_and_leave_unrelated_content() {
        assert_eq!(
            insertion("안녕 🌍 친구", (3, 4), "T3"),
            ("안녕 T3 친구".into(), 5)
        );
        assert_eq!(
            insertion("earlier", (7, 7), "later"),
            ("earlier later".into(), 13)
        );
        let text = clean_text(
            "Read **this**.\n\n~~~sh\nhidden\n~~~\n\nNow [continue](https://example.invalid).",
            true,
        );
        assert!(text.contains("Read this.") && !text.contains("hidden") && !text.contains("https"));
    }
}
