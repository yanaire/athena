use super::*;
use crate::{
    jobs::{Job, Jobs},
    locale::{message, tr},
    settings::{forms::card, heading},
};
use std::collections::HashMap;
use zeroize::Zeroize;
struct Reply {
    path: String,
    result: Result<Value, String>,
    id: u64,
}
pub(super) struct Manager {
    pub status: Value,
    pub local: Value,
    pub tab: usize,
    models: Value,
    keys: Value,
    catalogs: HashMap<String, Value>,
    remote_models: Value,
    rx: mpsc::Receiver<Reply>,
    tx: mpsc::Sender<Reply>,
    id: u64,
    progress: HashMap<String, u64>,
    open: bool,
    last: Instant,
    feedback: Option<(&'static str, &'static str)>,
    failure: Option<String>,
    model_search: String,
    language_filter: bool,
    show_all: bool,
    tts: bool,
    key: zeroize::Zeroizing<String>,
    service: String,
    auth: Value,
    code: zeroize::Zeroizing<String>,
    devices: Vec<String>,
    remove: Option<String>,
    install: Option<(String, String)>,
}
impl Default for Manager {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            status: Value::Null,
            local: Value::Null,
            tab: 0,
            models: Value::Null,
            keys: Value::Null,
            catalogs: HashMap::new(),
            remote_models: Value::Null,
            rx,
            tx,
            id: 0,
            progress: HashMap::new(),
            open: false,
            last: Instant::now(),
            feedback: None,
            failure: None,
            model_search: String::new(),
            language_filter: false,
            show_all: false,
            tts: false,
            key: Default::default(),
            code: Default::default(),
            service: "openai".into(),
            auth: Value::Null,
            devices: vec![],
            remove: None,
            install: None,
        }
    }
}
impl Manager {
    pub fn request(&mut self, jobs: &Jobs, ctx: &Context, path: &str, input: Value) {
        if self.progress.contains_key(path) {
            return;
        }
        self.id += 1;
        let id = self.id;
        self.progress.insert(path.to_string(), id);
        let api = jobs.workspace.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let path = path.to_owned();
        jobs.runtime.spawn(async move {
            let result = api.voice(&path, input).await.map_err(|e| e.to_string());
            let _ = tx.send(Reply { path, id, result });
            ctx.request_repaint();
        });
    }
    fn refresh(&mut self, jobs: &Jobs, ctx: &Context) {
        for path in ["status", "models", "synthesis/local/models", "cloud/keys"] {
            self.request(jobs, ctx, path, json!({}));
        }
    }
    pub fn tick(&mut self, jobs: &Jobs, ctx: &Context, visible: bool) {
        if self.id == 0 {
            self.request(jobs, ctx, "status", json!({}));
        }
        if self.open != visible {
            self.open = visible;
            self.key.zeroize();
            self.code.zeroize();
            self.auth = Value::Null;
            self.remove = None;
            self.feedback = None;
            self.failure = None;
            if visible {
                self.refresh(jobs, ctx);
            }
        }
        while let Ok(Reply { path, id, result }) = self.rx.try_recv() {
            if self.progress.get(&path) != Some(&id) {
                continue;
            }
            self.progress.remove(&path);
            if path.ends_with("/download") {
                self.install = None;
            }
            match result {
                Err(msg) => self.failure = Some(msg),
                Ok(value) => match path.as_str() {
                    "status" | "acceleration" | "model-unload-timeout" => self.status = value,
                    "models" => self.models = value,
                    "synthesis/local/models" => self.local = value,
                    "cloud/keys" => self.keys = value,
                    "cloud/openrouter/models" => self.remote_models = value,
                    "cloud/openrouter/sign-in" if visible => {
                        self.auth = value;
                        ctx.open_url(egui::OpenUrl::new_tab(s(&self.auth, "authorizationUrl")));
                    }
                    p if p.starts_with("synthesis/") && p.ends_with("/models") => {
                        self.catalogs
                            .insert(p.split('/').nth(1).unwrap().into(), value);
                    }
                    _ => {
                        self.feedback = Some(if value["cancelled"] == true {
                            ("Download canceled.", "다운로드를 취소했습니다.")
                        } else {
                            ("Changes applied.", "변경 사항을 적용했습니다.")
                        });
                        if path.ends_with("/code") || path.ends_with("/key") {
                            self.auth = Value::Null;
                        }
                        self.refresh(jobs, ctx);
                    }
                },
            }
        }
        if visible && self.install.is_some() {
            if self.last.elapsed() > Duration::from_millis(500) {
                self.last = Instant::now();
                self.request(
                    jobs,
                    ctx,
                    if self.tts {
                        "synthesis/local/models"
                    } else {
                        "models"
                    },
                    json!({}),
                );
            }
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }
}
fn title(id: &str) -> &str {
    match id {
        "auto" => tr("Auto", "자동 감지"),
        "ko" => "한국어",
        "en" => "English",
        "ja" => "日本語",
        "zh" => "中文",
        "fr" => "Français",
        "es" => "Español",
        "de" => "Deutsch",
        "ru" => "Русский",
        "toggle" => tr("Toggle", "한 번씩 눌러 전환"),
        "hold" => tr("Hold", "누르는 동안"),
        "off" => tr("Off", "사용 안 함"),
        "system" => tr("System voices", "시스템 음성"),
        "local" => tr("On this device", "이 컴퓨터"),
        "openai" => "OpenAI",
        "xai" => "xAI",
        "openrouter" => "OpenRouter",
        "elevenlabs" => "ElevenLabs",
        "cpu" => "CPU",
        "never" => tr("Never", "계속 유지"),
        "immediately" => tr("Immediately", "즉시"),
        "min_2" => tr("After 2 minutes", "2분"),
        "min_5" => tr("After 5 minutes", "5분"),
        "min_10" => tr("After 10 minutes", "10분"),
        "min_15" => tr("After 15 minutes", "15분"),
        "hour_1" => tr("After 1 hour", "1시간"),
        _ => id,
    }
}
// Keep the original ID salt when the UI language changes mid-selection.
fn choice(ui: &mut Ui, (en, ko): (&str, &str), value: &mut String, items: &[&str]) -> bool {
    let before = value.clone();
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(en, ko));
        egui::ComboBox::from_id_salt(ko)
            .selected_text(title(value))
            .show_ui(ui, |ui| {
                for id in items {
                    ui.selectable_value(value, (*id).to_owned(), title(id));
                }
            });
    });
    before != *value
}

fn select_model(ui: &mut Ui, (en, ko): (&str, &str), id: &mut String, catalog: &Value) -> bool {
    let old = id.clone();
    let list = rows(catalog, "models");
    if list.is_empty() {
        return false;
    }
    let selected = list
        .iter()
        .find(|item| item["id"] == *id)
        .map_or(tr("Select a model", "모델 선택"), |item| {
            s(item, "name")
        });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(en, ko));
        egui::ComboBox::from_id_salt(ko)
            .selected_text(selected)
            .width(218.)
            .show_ui(ui, |ui| {
                for model in list {
                    let state = if model["install"].is_object()
                        && model["install"]["state"] != "installed"
                    {
                        tr(" · Download required", " · 설치 필요")
                    } else {
                        ""
                    };
                    ui.selectable_value(
                        id,
                        s(model, "id").to_owned(),
                        format!("{}{state}", s(model, "name")),
                    );
                }
            });
    });
    *id != old
}

impl App {
    pub fn voice_options(&mut self, ui: &mut Ui) {
        let prefs = &mut self.settings.prefs.voice;
        let t = &mut self.voice.manager;
        let jobs = &self.jobs;
        let mut patch = None;
        let mut preview = None;
        ui.horizontal_wrapped(|ui| {
            for (i, label) in [
                tr("Transcription", "받아쓰기"),
                tr("Read aloud", "읽어주기"),
                tr("Local models", "로컬 모델"),
                tr("Cloud keys", "클라우드 키"),
            ]
            .iter()
            .enumerate()
            {
                if ui.selectable_label(t.tab == i, *label).clicked() {
                    t.tab = i;
                    t.failure = None;
                    t.feedback = None;
                    t.key.zeroize();
                    t.code.zeroize();
                }
            }
            if button(ui, Icon::Refresh, "", false)
                .on_hover_text(tr("Refresh", "새로고침"))
                .clicked()
            {
                t.refresh(jobs, ui.ctx());
            }
            if !t.progress.is_empty() {
                ui.spinner();
            }
        });
        if let Some(message) = &t.failure {
            ui.colored_label(error_color(), message);
        } else if let Some((en, ko)) = t.feedback {
            ui.colored_label(success(), tr(en, ko));
        }
        match t.tab {
            0 => {
                heading(ui, tr("Input", "음성 입력"));
                card(ui, |ui| {
                    choice(
                        ui,
                        ("Transcribe with", "음성 인식"),
                        &mut prefs.service,
                        &["local", "openai", "xai", "openrouter", "elevenlabs"],
                    );
                    if prefs.service == "local" {
                        ui.horizontal_wrapped(|ui| {
                            let label = match s(&t.status, "state") {
                                "missing-model" => tr("Model required", "모델 설치 필요"),
                                "transcribing" => tr("Transcribing…", "인식 중"),
                                "ready" => tr("Ready", "준비됨"),
                                _ => tr("Checking…", "확인 중"),
                            };
                            chip(
                                ui,
                                label,
                                if t.status["state"] == "ready" {
                                    success()
                                } else {
                                    muted()
                                },
                            );
                            ui.label(s(&t.status, "model"));
                            if ui.link(tr("Manage models", "모델 관리")).clicked() {
                                t.tab = 2;
                                t.tts = false;
                            }
                        });
                        caption(
                            ui,
                            tr(
                                "Local models transcribe audio on this device.",
                                "로컬 모델로 받아쓴 음성은 이 컴퓨터에서 처리합니다.",
                            ),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            if t.keys[&prefs.service] != true {
                                ui.colored_label(error_color(), tr("No API key is set.", "연결된 API 키가 없습니다."));
                                if ui.link(tr("Add key", "키 등록")).clicked() {
                                    t.tab = 3;
                                    t.service = prefs.service.clone();
                                }
                            }
                            caption(
                                ui,
                                &message!(
                                    "After recording, your audio and transcription hints are sent to {}.", "녹음 후 {}에 음성 파일과 인식 힌트를 보냅니다.",
                                    title(&prefs.service)
                                ),
                            );
                        });
                        if prefs.service == "openrouter" {
                            if ui
                                .button(tr("Load transcription models", "받아쓰기 모델 조회"))
                                .clicked()
                            {
                                t.request(jobs, ui.ctx(), "cloud/openrouter/models", json!({}));
                            }
                            select_model(
                                ui,
                                ("Model", "모델"),
                                &mut prefs.remote_model,
                                &t.remote_models,
                            );
                            if t.remote_models.is_null() {
                                ui.text_edit_singleline(&mut prefs.remote_model);
                            }
                        }
                    }
                    choice(
                        ui,
                        ("Language", "입력 언어"),
                        &mut prefs.language,
                        &[
                            "auto", "ko", "en", "ja", "zh", "de", "fr", "es", "ru", "it", "pt",
                            "vi", "th", "ar", "hi", "id", "nl", "tr", "pl", "uk",
                        ],
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Microphone priority", "마이크 우선순위"));
                        if ui.button(tr("Refresh microphones", "장치 찾기")).clicked() {
                            match audio::microphones() {
                                Ok(all) => t.devices = all,
                                Err(e) => t.failure = Some(e.to_string()),
                            }
                        }
                        if !t.devices.is_empty() {
                            ui.menu_button(tr("Add microphone", "장치 추가"), |ui| {
                                for name in &t.devices {
                                    if ui
                                        .add_enabled(
                                            !prefs.devices.contains(name),
                                            egui::Button::new(name),
                                        )
                                        .clicked()
                                    {
                                        prefs.devices.push(name.clone());
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                    let mut remove = None;
                    for i in 0..prefs.devices.len() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{}. {}", i + 1, prefs.devices[i]));
                            if i > 0 && ui.small_button(tr("Move up", "위로")).clicked() {
                                prefs.devices.swap(i - 1, i);
                            }
                            if ui.small_button(tr("Remove", "제거")).clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        prefs.devices.remove(i);
                    }
                    caption(
                        ui,
                        tr(
                            "The first connected microphone in the list is used. An empty list uses the system default.",
                            "목록에서 연결된 첫 장치를 사용합니다. 목록이 비어 있으면 시스템 기본 마이크로 녹음합니다.",
                        ),
                    );
                    choice(
                        ui,
                        ("Dictation shortcut", "받아쓰기 단축키"),
                        &mut prefs.mode,
                        &["auto", "hold", "toggle"],
                    );
                    caption(
                        ui,
                        tr(
                            "In Auto mode, tap to start or stop. Hold for at least 0.3 seconds to record until you release.",
                            "자동 모드에서 단축키를 짧게 누르면 녹음이 전환됩니다. 0.3초 이상 누르면 놓을 때 종료됩니다.",
                        ),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut prefs.filter, tr("Silence filtering", "무음 걸러내기"));
                        ui.checkbox(&mut prefs.fillers, tr("Remove filler words", "추임새 제거"));
                        if prefs.service == "local" {
                            ui.checkbox(
                                &mut prefs.stream,
                                tr("Streaming transcription", "실시간 인식"),
                            );
                            ui.add_enabled(
                                t.status["supportsTranslation"] == true,
                                egui::Checkbox::new(
                                    &mut prefs.translate,
                                    tr("Translate to English", "영어로 번역"),
                                ),
                            );
                        }
                    });
                });
                heading(ui, tr("Your dictionary", "사용자 사전"));
                card(ui, |ui| {
                    caption(
                        ui,
                        tr(
                            "Enter one term per line. After the equals sign, list alternate spellings separated by commas.",
                            "한 줄에 한 단어를 적으세요. 등호 다음에 쉼표로 구분한 발음을 적으면 해당 단어로 바뀝니다.",
                        ),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut prefs.dictionary)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3)
                            .hint_text(tr(
                                "T3 Code = T three code, tea three code\nRust = rust",
                                "T3 Code = 티쓰리 코드, 티 스리 코드\nRust = 러스트",
                            )),
                    );
                    ui.checkbox(
                        &mut prefs.cleanup,
                        tr(
                            "Clean up transcripts",
                            "받아쓴 문장을 텍스트 생성 모델로 다듬기",
                        ),
                    );
                    if prefs.cleanup {
                        ui.colored_label(
                            accent(),
                            tr("The transcript, current draft and dictionary are sent to the selected cleanup model.", "받아쓴 내용, 현재 초안과 사용자 사전이 선택한 모델로 전송됩니다."),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.label(tr("Correction cue", "정정 신호"));
                            ui.add(
                                egui::TextEdit::singleline(&mut prefs.correction)
                                    .hint_text(tr("scratch that", "다시 말할게"))
                                    .desired_width(155.),
                            );
                        });
                        ui.add(
                            egui::TextEdit::multiline(&mut prefs.instructions)
                                .hint_text(tr(
                                    "Cleanup instructions · Leave blank to use the default",
                                    "다듬기 지침 · 비워두면 기본 지침 적용",
                                ))
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                        let locked = crate::settings::lock_note(
                            ui,
                            crate::settings::Policy::from_config(&self.config)
                                .setting("speechPostProcessingModelSelection"),
                        );
                        if ui
                            .add_enabled(
                                !locked,
                                egui::Button::new(tr(
                                    "Use the current chat model",
                                    "현재 대화 모델로 다듬기",
                                )),
                            )
                            .clicked()
                        {
                            patch = Some(
                                json!({"speechPostProcessingModelSelection":{"instanceId":self.provider,"model":self.model}}),
                            );
                        }
                        if ui
                            .add_enabled(
                                !locked,
                                egui::Button::new(tr(
                                    "Use the default text generation model",
                                    "텍스트 생성 기본값으로 복원",
                                )),
                            )
                            .clicked()
                        {
                            patch = Some(json!({"speechPostProcessingModelSelection":null}));
                        }
                    }
                });
            }
            1 => {
                heading(ui, tr("Read aloud", "답변 읽어주기"));
                card(ui, |ui| {
                    if choice(
                        ui,
                        ("Speech provider", "음성 제공자"),
                        &mut prefs.speaker,
                        &["off", "system", "local", "xai", "openrouter", "elevenlabs"],
                    ) {
                        prefs.voice.clear();
                        prefs.model = match prefs.speaker.as_str() {
                            "local" => "kokoro-82m",
                            "xai" => "grok-tts",
                            "elevenlabs" => "eleven_multilingual_v2",
                            "openrouter" => "qwen/qwen-audio-3.0-tts-flash",
                            _ => "",
                        }
                        .into();
                    }
                    let provider = prefs.speaker.as_str();
                    if !matches!(provider, "off" | "system") {
                        if provider == "local" {
                            if ui
                                .link(tr("Manage local speech models", "로컬 음성 모델 관리"))
                                .clicked()
                            {
                                t.tab = 2;
                                t.tts = true;
                            }
                        } else {
                            caption(
                                ui,
                                &message!(
                                    "When you select Read aloud, the reply text is sent to {}.",
                                    "읽기를 누르면 답변 본문을 {}로 전송합니다.",
                                    title(provider)
                                ),
                            );
                            if t.keys[provider] != true
                                && ui.button(tr("Add API key", "API 키 등록")).clicked()
                            {
                                t.tab = 3;
                                t.service = provider.to_string();
                            }
                            if ui
                                .button(tr("Load available voices", "사용할 수 있는 목소리 조회"))
                                .clicked()
                            {
                                t.request(
                                    jobs,
                                    ui.ctx(),
                                    &format!("synthesis/{provider}/models"),
                                    json!({}),
                                );
                            }
                        }
                        if let Some(catalog) = if provider == "local" {
                            Some(&t.local)
                        } else {
                            t.catalogs.get(provider)
                        } {
                            if select_model(
                                ui,
                                ("Read-aloud model", "읽기 모델"),
                                &mut prefs.model,
                                catalog,
                            ) {
                                prefs.voice.clear();
                            }
                            if let Some(model) = rows(catalog, "models")
                                .iter()
                                .find(|m| m["id"] == prefs.model)
                            {
                                if model["install"]["state"] == "downloadable" {
                                    ui.colored_label(
                                        error_color(),
                                        tr(
                                            "Download this model first.",
                                            "먼저 이 모델을 설치하세요.",
                                        ),
                                    );
                                }
                                let voices = rows(model, "voices");
                                if !voices.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(tr("Voice", "목소리"));
                                        egui::ComboBox::from_id_salt("read-voice")
                                            .selected_text(if prefs.voice.is_empty() {
                                                tr("Default voice", "기본 목소리")
                                            } else {
                                                &prefs.voice
                                            })
                                            .show_ui(ui, |ui| {
                                                for name in voices.iter().filter_map(Value::as_str)
                                                {
                                                    ui.selectable_value(
                                                        &mut prefs.voice,
                                                        name.into(),
                                                        model["voiceNames"][name]
                                                            .as_str()
                                                            .unwrap_or(name),
                                                    );
                                                }
                                            });
                                    });
                                }
                            }
                        }
                    }
                    if provider != "off" {
                        ui.add(
                            egui::Slider::new(&mut prefs.speed, 0.7..=1.5)
                                .step_by(0.05)
                                .text(tr("Speed", "재생 속도"))
                                .suffix("×"),
                        );
                        ui.checkbox(
                            &mut prefs.skip_code,
                            tr("Skip code blocks", "코드 블록 건너뛰기"),
                        );
                        ui.checkbox(
                            &mut prefs.background,
                            tr(
                                "Keep playing in the background",
                                "다른 앱을 사용할 때도 계속 재생",
                            ),
                        );
                        if button(
                            ui,
                            Icon::Listen,
                            if self.voice.reading.is_some() {
                                tr("Stop", "듣기 중지")
                            } else {
                                tr("Preview", "미리 듣기")
                            },
                            false,
                        )
                        .clicked()
                        {
                            preview = Some(if prefs.language == "ko" {
                                "안녕하세요. T3 Code에서 음성으로 답변을 들어보세요."
                            } else {
                                "Listen to your code review while you work."
                            });
                        }
                        caption(
                            ui,
                            tr(
                                "Select the speaker next to a completed reply to read it aloud.",
                                "완료된 답변 옆 스피커를 누르면 읽기가 시작됩니다.",
                            ),
                        );
                    }
                });
            }
            2 => t.models_ui(ui, jobs, prefs),
            _ => t.cloud_ui(ui, jobs),
        }
        if let Some(patch) = patch {
            self.load(
                Job::Settings,
                "server.updateSettings",
                json!({"patch":patch}),
            );
        }
        if let Some(text) = preview {
            self.start_reading(ui.ctx(), "preview".into(), text.into());
        }
    }
}

fn bytes(size: u64) -> String {
    if size > 1_000_000_000 {
        format!("{:.2} GB", size as f64 / 1e9)
    } else {
        format!("{:.0} MB", size as f64 / 1e6)
    }
}
impl Manager {
    fn models_ui(&mut self, ui: &mut Ui, jobs: &Jobs, prefs: &Preferences) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_value(&mut self.tts, false, tr("Transcription", "음성 인식"))
                .clicked()
                || ui
                    .selectable_value(&mut self.tts, true, tr("Speech synthesis", "음성 합성"))
                    .clicked()
            {
                self.remove = None;
                self.model_search.clear();
            }
        });
        let prefix = if self.tts {
            "synthesis/local/models"
        } else {
            "models"
        };
        if !self.tts {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let label = s(&self.status, "model");
                    ui.strong(if label.is_empty() {
                        tr("Default model", "기본 모델")
                    } else {
                        label
                    });
                    let available = self.status["state"] == "ready";
                    let loaded = self.status["modelLoadState"] == "loaded";
                    chip(
                        ui,
                        if loaded {
                            tr("Loaded", "메모리에 로드됨")
                        } else if available {
                            tr("Available", "사용 가능")
                        } else {
                            tr("Download required", "설치 필요")
                        },
                        if available { success() } else { muted() },
                    );
                    if available
                        && ui
                            .button(if loaded {
                                tr("Unload now", "메모리 비우기")
                            } else {
                                tr("Preload", "미리 불러오기")
                            })
                            .clicked()
                    {
                        self.request(
                            jobs,
                            ui.ctx(),
                            if loaded {
                                "models/unload"
                            } else {
                                "models/prepare"
                            },
                            json!({}),
                        );
                    }
                });
                let mut acceleration = s(&self.status, "acceleration").to_owned();
                let old = acceleration.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Hardware", "가속"));
                    ui.selectable_value(&mut acceleration, "auto".into(), tr("Auto", "자동"));
                    ui.selectable_value(&mut acceleration, "cpu".into(), "CPU");
                    for device in rows(&self.status, "gpuDevices") {
                        ui.selectable_value(
                            &mut acceleration,
                            format!("gpu:{}", s(device, "id")),
                            s(device, "name"),
                        );
                    }
                });
                if old != acceleration {
                    self.request(
                        jobs,
                        ui.ctx(),
                        "acceleration",
                        json!({"acceleration":acceleration}),
                    );
                }
                let mut timeout = s(&self.status, "modelUnloadTimeout").to_owned();
                if choice(
                    ui,
                    ("Unload model", "미사용 시 메모리 비우기"),
                    &mut timeout,
                    &[
                        "never",
                        "immediately",
                        "min_2",
                        "min_5",
                        "min_10",
                        "min_15",
                        "hour_1",
                    ],
                ) {
                    self.request(
                        jobs,
                        ui.ctx(),
                        "model-unload-timeout",
                        json!({"timeout":timeout}),
                    );
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.model_search)
                    .desired_width(175.)
                    .hint_text(tr("Search models", "모델 검색")),
            );
            if prefs.language != "auto" {
                ui.checkbox(
                    &mut self.language_filter,
                    tr("Supports the selected language", "입력 언어 지원"),
                );
            }
            ui.checkbox(&mut self.show_all, tr("Show all", "전체 목록"));
            if button(
                ui,
                Icon::Folder,
                tr("Use existing folder", "기존 폴더 연결"),
                false,
            )
            .on_hover_text(tr(
                "Only verified files are linked. Required speech engines will be downloaded.",
                "확인된 파일만 연결합니다. 필요한 실행 엔진은 내려받습니다.",
            ))
            .clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.request(
                    jobs,
                    ui.ctx(),
                    &format!("{prefix}/link"),
                    json!({"path":path}),
                );
            }
        });
        caption(
            ui,
            tr(
                "Models are stored on this device. Installation also downloads the matching speech engine.",
                "모델은 이 컴퓨터에 저장됩니다. 설치할 때 일치하는 음성 엔진도 함께 내려받습니다.",
            ),
        );
        let catalog = if self.tts { &self.local } else { &self.models };
        let mut list: Vec<_> = rows(catalog, "models")
            .iter()
            .filter(|m| {
                let name = s(m, "name").to_lowercase();
                let search = self.model_search.trim().to_lowercase();
                let install = if self.tts { &m["install"] } else { m };
                (name.contains(&search) || s(m, "id").to_lowercase().contains(&search))
                    && (!search.is_empty()
                        || self.show_all
                        || m["recommended"] == true
                        || install["state"] != "downloadable"
                        || name.contains("tiny")
                        || name.contains("piper")
                        || name.contains("small"))
                    && (!self.language_filter
                        || prefs.language == "auto"
                        || rows(m, "languages").iter().any(|v| v == &prefs.language))
            })
            .cloned()
            .collect();
        list.sort_by_key(|m| {
            let state = if self.tts { &m["install"] } else { m };
            (
                m["active"] != true,
                state["state"] == "downloadable",
                m["recommended"] != true,
            )
        });
        if self.tts && catalog["wordTimingModel"].is_object() {
            list.push(json!({"id":"word-timing","name":tr("Word timing", "단어별 재생 위치 맞추기"),"description":tr("Aligns the audio and text to highlight each word more accurately.", "음성과 텍스트를 대조해 읽는 위치의 정확도를 높입니다."),"install":catalog["wordTimingModel"]}));
        }
        if list.is_empty() {
            caption(
                ui,
                tr(
                    "No models match. Check your search or filters.",
                    "표시할 모델이 없습니다. 검색어나 필터를 확인하세요.",
                ),
            );
        }
        for m in list {
            let id = s(&m, "id");
            let installed = if self.tts { &m["install"] } else { &m };
            let ready = installed["state"] == "installed";
            let size = installed["size"].as_u64().unwrap_or_default();
            let input = json!({"modelId":id});
            ui.push_id(id, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(s(&m, "name"));
                        chip(ui, &bytes(size), muted());
                        if m["active"] == true {
                            chip(ui, tr("Selected", "선택됨"), success());
                        } else if m["recommended"] == true {
                            chip(ui, tr("Recommended", "추천"), accent());
                        }
                        if m["supportsStreaming"] == true {
                            chip(ui, tr("Streaming", "실시간"), accent());
                        }
                        if ready {
                            if !self.tts
                                && m["active"] != true
                                && ui.button(tr("Use model", "선택")).clicked()
                            {
                                self.request(jobs, ui.ctx(), "models/select", input.clone());
                            }
                            if self.tts && ui.button(tr("Preload", "미리 불러오기")).clicked()
                            {
                                self.request(
                                    jobs,
                                    ui.ctx(),
                                    "synthesis/local/prepare",
                                    json!({"model":id}),
                                );
                            }
                            if self.remove.as_deref() == Some(id) {
                                if ui.button(tr("Confirm removal", "제거 확인")).clicked() {
                                    self.request(
                                        jobs,
                                        ui.ctx(),
                                        &format!("{prefix}/remove"),
                                        input.clone(),
                                    );
                                    self.remove = None;
                                }
                                if ui.button(tr("Keep", "유지")).clicked() {
                                    self.remove = None;
                                }
                            } else if ui
                                .small_button(if installed["linkedFrom"].is_string() {
                                    tr("Unlink", "연결 해제")
                                } else {
                                    tr("Remove", "제거")
                                })
                                .clicked()
                            {
                                self.remove = Some(id.into());
                            }
                        } else if self.install.as_ref().is_some_and(|e| e.0 == id) {
                            if ui.button(tr("Cancel", "취소")).clicked() {
                                self.request(
                                    jobs,
                                    ui.ctx(),
                                    &format!("{prefix}/cancel"),
                                    input.clone(),
                                );
                            }
                        } else if ui
                            .add_enabled(
                                self.install.is_none(),
                                egui::Button::new(tr("Download", "다운로드")),
                            )
                            .clicked()
                        {
                            self.failure = None;
                            self.feedback = None;
                            self.install = Some((id.to_string(), prefix.to_string()));
                            self.request(
                                jobs,
                                ui.ctx(),
                                &format!("{prefix}/download"),
                                input.clone(),
                            );
                        }
                    });
                    caption(ui, s(&m, "description"));
                    if let Some(origin) = installed["linkedFrom"].as_str() {
                        caption(ui, origin);
                    }
                    if let Some(n) = installed["downloaded"].as_u64() {
                        ui.add(egui::ProgressBar::new(n as f32 / size.max(1) as f32).text(
                            if installed["state"] == "verifying" {
                                tr("Verifying download…", "검증 중").to_owned()
                            } else {
                                bytes(n)
                            },
                        ));
                    }
                })
            });
        }
    }
    fn cloud_ui(&mut self, ui: &mut Ui, jobs: &Jobs) {
        heading(ui, tr("Cloud speech services", "클라우드 음성 서비스"));
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for name in ["openai", "xai", "openrouter", "elevenlabs"] {
                    if ui
                        .selectable_label(self.service == name, title(name))
                        .clicked()
                    {
                        self.service = name.into();
                        self.key.zeroize();
                        self.code.zeroize();
                        self.auth = Value::Null;
                    }
                }
            });
            let saved = self.keys[&self.service] == true;
            ui.horizontal_wrapped(|ui| {
                chip(
                    ui,
                    if saved {
                        tr("Key saved", "키 등록됨")
                    } else {
                        tr("Not connected", "미연결")
                    },
                    if saved { success() } else { muted() },
                );
                ui.add(
                    egui::TextEdit::singleline(&mut *self.key)
                        .desired_width(240.)
                        .password(true)
                        .hint_text(tr("API key", "API 키")),
                );
                let path = format!("cloud/{}/key", self.service);
                if ui
                    .add_enabled(
                        !self.key.trim().is_empty(),
                        egui::Button::new(if saved {
                            tr("Replace key", "키 교체")
                        } else {
                            tr("Save", "저장")
                        }),
                    )
                    .clicked()
                {
                    self.request(jobs, ui.ctx(), &path, json!({"key":self.key.trim()}));
                    self.key.zeroize();
                }
                if saved && ui.button(tr("Delete key", "키 삭제")).clicked() {
                    self.request(jobs, ui.ctx(), &path, json!({"key":null}));
                }
            });
            caption(
                ui,
                tr(
                    "Keys are encrypted in the host profile and are not shown after you save them.",
                    "키는 호스트 프로필에 암호화해 저장합니다. 등록 후에는 화면에 표시되지 않습니다.",
                ),
            );
            if self.service == "openrouter" {
                ui.separator();
                if ui
                    .button(tr("Sign in with OpenRouter", "OpenRouter에서 로그인"))
                    .clicked()
                {
                    self.request(
                        jobs,
                        ui.ctx(),
                        "cloud/openrouter/sign-in",
                        json!({"callbackUrl":null}),
                    );
                }
                if let Some(state) = self.auth["state"].as_str().map(str::to_owned) {
                    ui.hyperlink_to(
                        tr("Reopen sign-in page", "인증 페이지 다시 열기"),
                        s(&self.auth, "authorizationUrl"),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut *self.code)
                                .desired_width(240.)
                                .password(true)
                                .hint_text(tr("One-time code", "일회용 인증 코드")),
                        );
                        if ui
                            .add_enabled(
                                !self.code.trim().is_empty(),
                                egui::Button::new(tr("Verify", "인증")),
                            )
                            .clicked()
                        {
                            self.request(
                                jobs,
                                ui.ctx(),
                                "cloud/openrouter/sign-in/code",
                                json!({"state":state,"code":self.code.trim()}),
                            );
                            self.code.zeroize();
                            self.auth = Value::Null;
                        }
                    });
                }
            }
        });
    }
}
#[cfg(feature = "smoke")]
impl Manager {
    pub fn idle(&self) -> bool {
        self.progress.is_empty()
    }
}
