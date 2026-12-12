use super::*;
use forms::{card, text};
use zeroize::Zeroize;

#[derive(Default)]
pub(super) struct Writing {
    visible: bool,
    edit: Option<Editor>,
    choice: Value,
    instructions: String,
    pub catalog: Value,
    error: String,
}
struct Editor {
    slug: String,
    saved: bool,
    fields: Value,
    secret: String,
    stored: bool,
    clear: bool,
    test_model: String,
    remove: bool,
    reference: bool,
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}
impl Editor {
    fn open(slug: &str, source: &Value) -> Self {
        let mut fields = if source.is_object() {
            source.clone()
        } else {
            json!({"kind":"openaiCompatible","enabled":true,"baseUrl":"","label":""})
        };
        let stored = fields["apiKey"] == "••••••";
        let reference = fields["apiKey"].is_object();
        if !reference {
            fields["apiKey"] = json!({"provider":"","reference":""});
        }
        Self {
            slug: slug.into(),
            saved: source.is_object(),
            fields,
            stored,
            secret: String::new(),
            clear: false,
            test_model: String::new(),
            remove: false,
            reference,
        }
    }
    fn config(&self) -> Value {
        let mut v = self.fields.clone();
        if !self.reference {
            v["apiKey"] = if self.stored && !self.clear && self.secret.is_empty() {
                json!("••••••")
            } else {
                json!(self.secret)
            };
        }
        if s(&v, "label").trim().is_empty() {
            v.as_object_mut().unwrap().remove("label");
        }
        v
    }
    fn form(
        &mut self,
        ui: &mut Ui,
        settings: &Value,
        catalog: &Value,
        policy: Policy<'_>,
    ) -> Option<Action> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if button(ui, Icon::Back, "텍스트 생성", false).clicked() {
                action = Some(Action::Close);
            }
            ui.strong(if self.saved {
                "API 편집"
            } else {
                "텍스트 생성 API 추가"
            });
        });
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled(
                    !self.saved,
                    egui::TextEdit::singleline(&mut self.slug)
                        .desired_width(155.)
                        .hint_text("고유 ID"),
                );
                text(ui, &mut self.fields, "label", "표시 이름 (선택)", 184.);
                forms::checkbox(ui, &mut self.fields, "enabled", "사용");
            });
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut self.fields["kind"],
                    json!("openaiCompatible"),
                    "OpenAI 호환",
                );
                ui.selectable_value(&mut self.fields["kind"], json!("anthropic"), "Anthropic");
            });
            text(
                ui,
                &mut self.fields,
                "baseUrl",
                "기본 URL (예: http://127.0.0.1:8080/v1)",
                f32::INFINITY,
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("API 키");
                ui.selectable_value(&mut self.reference, false, "직접 입력");
                ui.selectable_value(&mut self.reference, true, "비밀 관리 서비스");
            });
            if self.reference {
                let source = &mut self.fields["apiKey"];
                egui::ComboBox::from_id_salt("text-secret-source")
                    .selected_text(s(source, "provider"))
                    .show_ui(ui, |ui| {
                        for (name, cfg) in settings["secretProviders"]
                            .as_object()
                            .into_iter()
                            .flatten()
                        {
                            ui.selectable_value(
                                &mut source["provider"],
                                json!(name),
                                s(cfg, "label"),
                            );
                        }
                    });
                text(ui, source, "reference", "항목 경로", f32::INFINITY);
            } else {
                let hint = if self.stored && !self.clear {
                    "저장된 키 유지 · 변경하려면 새 키 입력"
                } else {
                    "로컬 서버는 비워 둘 수 있습니다"
                };
                let mut out = egui::TextEdit::singleline(&mut self.secret)
                    .password(true)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .char_limit(32768)
                    .show(ui);
                out.state.clear_undoer();
                out.state.store(ui.ctx(), out.response.id);
                if self.stored {
                    ui.checkbox(&mut self.clear, "기존 키 지우기");
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if button(ui, Icon::Refresh, "모델 조회", false).clicked() {
                    action = Some(Action::Fetch(false));
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.test_model)
                        .desired_width(195.)
                        .hint_text("테스트 모델 ID (선택)"),
                );
                if !rows(catalog, "models").is_empty() {
                    model_menu(ui, catalog, &mut self.test_model);
                }
                if button(ui, Icon::Check, "연결 테스트", false).clicked() {
                    action = Some(Action::Fetch(true));
                }
            });
            caption(
                ui,
                "연결 테스트는 선택한 모델에 짧은 요청을 한 번 보냅니다. 사용료가 발생할 수 있습니다.",
            );
            if let Some(id) = catalog["testedModel"].as_str() {
                ui.colored_label(success(), format!("응답 확인  {id}"));
            }
        });
        let locked = lock_note(
            ui,
            policy.setting(&format!("textGenerators.{}", self.slug.trim())),
        );
        ui.horizontal_wrapped(|ui| {
            if locked {
                ui.disable();
            }
            if primary(ui, Icon::Check, "저장").clicked() {
                action = Some(Action::Save);
            }
            if self.saved
                && ui
                    .button(if self.remove {
                        "삭제 확인"
                    } else {
                        "API 삭제"
                    })
                    .clicked()
            {
                if self.remove {
                    action = Some(Action::Remove);
                } else {
                    self.remove = true;
                }
            }
        });
        action
    }
}
fn model_menu(ui: &mut Ui, catalog: &Value, model: &mut String) {
    ui.menu_button(
        format!("모델 {}개", rows(catalog, "models").len()),
        |ui| {
            egui::ScrollArea::vertical()
                .max_height(236.)
                .show(ui, |ui| {
                    for item in rows(catalog, "models") {
                        if ui
                            .selectable_label(item["id"] == *model, s(item, "name"))
                            .on_hover_text(s(item, "id"))
                            .clicked()
                        {
                            *model = s(item, "id").to_owned();
                            ui.close();
                        }
                    }
                });
        },
    );
}
enum Action {
    Close,
    Fetch(bool),
    Save,
    Remove,
}

impl App {
    pub fn open_writing(&mut self) {
        let settings = &self.config["settings"];
        let choice = settings["textGenerationModelSelection"]
            .as_object()
            .or_else(|| settings["defaultModelSelection"].as_object())
            .cloned()
            .map(Value::Object)
            .unwrap_or_else(|| json!({"instanceId":self.provider,"model":self.model}));
        self.settings.writing = Writing {
            visible: true,
            choice,
            instructions: s(settings, "threadTitleInstructions").into(),
            ..Default::default()
        };
    }
    pub fn receive_generator(&mut self, job: Job, data: Value) {
        if job == Job::GeneratorSave {
            self.config["settings"] = data;
            self.settings.writing.edit = None;
            self.settings.writing.catalog = Value::Null;
            self.load(Job::Config, "server.getConfig", json!({}));
        } else {
            self.settings.writing.catalog = data;
        }
    }
    pub fn generator_error(&mut self, error: String) {
        self.settings.writing.error = error;
    }
    pub(super) fn writing_screen(&mut self, ui: &mut Ui) -> bool {
        let t = &mut self.settings.writing;
        if !t.visible {
            return false;
        }
        if !t.error.is_empty() {
            ui.colored_label(error_color(), &t.error);
        }
        if self.jobs.busy(Job::GeneratorList) || self.jobs.busy(Job::GeneratorSave) {
            ui.spinner();
            return true;
        }
        let settings = &self.config["settings"];
        let sources = &settings["textGenerators"];
        let policy = Policy::from_config(&self.config);
        if let Some(edit) = &mut t.edit {
            let Some(action) = edit.form(ui, settings, &t.catalog, policy) else {
                return true;
            };
            t.error.clear();
            let name = edit.slug.trim().to_owned();
            match action {
                Action::Close => {
                    t.edit = None;
                    t.catalog = Value::Null;
                }
                _ if name.is_empty() => t.error = "API ID를 입력하세요.".into(),
                _ if !edit.saved && sources.get(&name).is_some() => {
                    t.error = "이미 등록된 API입니다.".into()
                }
                Action::Save | Action::Remove => {
                    if matches!(action, Action::Remove)
                        && settings["textGenerationModelSelection"]["instanceId"] == name
                    {
                        t.error = "기본 모델을 다른 제공자로 변경한 뒤 삭제하세요.".into();
                        return true;
                    }
                    let data = if matches!(action, Action::Remove) {
                        Value::Null
                    } else {
                        edit.config()
                    };
                    self.load(
                        Job::GeneratorSave,
                        "server.updateSettings",
                        json!({"patch":{"textGenerators":{(name):data}}}),
                    );
                }
                Action::Fetch(test) => {
                    let mut input =
                        json!({"id":name,"config":edit.config(),"test":test,"refresh":true});
                    if !edit.test_model.trim().is_empty() {
                        input["model"] = json!(edit.test_model.trim());
                    }
                    self.load(Job::GeneratorList, "server.listTextGeneratorModels", input);
                }
            }
            return true;
        }
        ui.horizontal_wrapped(|ui| {
            if button(ui, Icon::Back, "제공자", false).clicked() {
                t.visible = false;
            }
            ui.strong("텍스트 생성");
            let denied = policy
                .denial("textGenerators")
                .or_else(|| policy.pinned("textGenerators").then(|| policy.reason()));
            let locked = lock_note(ui, denied);
            if ui
                .add_enabled_ui(!locked, |ui| button(ui, Icon::Plus, "API 추가", false))
                .inner
                .clicked()
            {
                t.edit = Some(Editor::open("", &Value::Null));
                t.catalog = Value::Null;
            }
        });
        caption(
            ui,
            "제목과 리뷰 가이드에 사용할 모델을 선택하세요. 별도 API를 등록하면 해당 서버로 요청 내용이 전송됩니다.",
        );
        let mut fetch = false;
        let mut save = false;
        let model_locked = policy.setting("textGenerationModelSelection");
        let prompt_locked = policy.setting("threadTitleInstructions");
        card(ui, |ui| {
            let mut current = s(&t.choice, "instanceId").to_owned();
            let mut model = s(&t.choice, "model").to_owned();
            ui.horizontal_wrapped(|ui| {
                if model_locked.is_some() {
                    ui.disable();
                }
                egui::ComboBox::from_id_salt("text-generator-source")
                    .selected_text(&current)
                    .show_ui(ui, |ui| {
                        for row in rows(&self.config, "providers").iter().filter(|v| {
                            matches!(s(v, "driver"), "codex" | "claudeAgent" | "pi")
                                && v["enabled"] != false
                        }) {
                            if ui
                                .selectable_value(
                                    &mut current,
                                    s(row, "instanceId").into(),
                                    s(row, "displayName"),
                                )
                                .changed()
                            {
                                model = s(&row["models"][0], "slug").to_owned();
                                t.catalog = Value::Null;
                            }
                        }
                        for (key, cfg) in sources
                            .as_object()
                            .into_iter()
                            .flatten()
                            .filter(|(_, cfg)| cfg["enabled"] != false)
                        {
                            if ui
                                .selectable_value(
                                    &mut current,
                                    key.clone(),
                                    cfg["label"].as_str().unwrap_or(key),
                                )
                                .changed()
                            {
                                model.clear();
                                t.catalog = Value::Null;
                            }
                        }
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut model)
                        .desired_width(182.)
                        .hint_text("모델 ID"),
                );
                if sources.get(&current).is_some() {
                    fetch = button(ui, Icon::Refresh, "모델 조회", false).clicked();
                    if !rows(&t.catalog, "models").is_empty() {
                        model_menu(ui, &t.catalog, &mut model);
                    }
                } else if let Some(provider) = rows(&self.config, "providers")
                    .iter()
                    .find(|p| p["instanceId"] == current)
                {
                    ui.menu_button("모델 선택", |ui| {
                        for m in rows(provider, "models") {
                            if ui
                                .selectable_value(&mut model, s(m, "slug").into(), s(m, "name"))
                                .clicked()
                            {
                                ui.close();
                            }
                        }
                    });
                }
            });
            lock_note(ui, model_locked.clone());
            if t.choice["instanceId"] != current || t.choice["model"] != model {
                t.choice = json!({"instanceId":current,"model":model});
            }
            ui.label("대화 제목 생성 지침");
            ui.add_enabled(
                prompt_locked.is_none(),
                egui::TextEdit::multiline(&mut t.instructions)
                    .desired_rows(2)
                    .char_limit(4096)
                    .hint_text("예시   변경 대상과 핵심 동작을 한국어로 간단히 작성하세요.")
                    .desired_width(f32::INFINITY),
            );
            lock_note(ui, prompt_locked.clone());
            let can_save = if model_locked.is_some() {
                prompt_locked.is_none()
            } else {
                !current.is_empty() && !model.trim().is_empty()
            };
            save = ui
                .add_enabled_ui(can_save, |ui| primary(ui, Icon::Check, "생성 설정 저장"))
                .inner
                .clicked();
        });
        for (key, cfg) in sources.as_object().into_iter().flatten() {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(cfg["label"].as_str().unwrap_or(key));
                    chip(ui, s(cfg, "kind"), muted());
                    if cfg["enabled"] == false {
                        chip(ui, "사용 안 함", muted());
                    }
                    let locked = lock_note(ui, policy.setting(&format!("textGenerators.{key}")));
                    if ui.add_enabled(!locked, egui::Button::new("편집")).clicked() {
                        t.edit = Some(Editor::open(key, cfg));
                        t.catalog = Value::Null;
                    }
                });
                caption(ui, s(cfg, "baseUrl"));
            });
        }
        if save || fetch {
            t.error.clear();
            let (job, method, input) = if save {
                let mut patch = json!({});
                if model_locked.is_none() {
                    patch["textGenerationModelSelection"] = t.choice.clone();
                }
                if prompt_locked.is_none() {
                    patch["threadTitleInstructions"] = json!(t.instructions.trim());
                }
                (
                    Job::GeneratorSave,
                    "server.updateSettings",
                    json!({"patch":patch}),
                )
            } else {
                (
                    Job::GeneratorList,
                    "server.listTextGeneratorModels",
                    json!({"id":t.choice["instanceId"],"refresh":true}),
                )
            };
            self.load(job, method, input);
        }
        true
    }
}
