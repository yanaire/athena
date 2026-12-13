use super::*;
mod intent;
use intent::{Action, Intent};

pub(super) struct Editor {
    intent: Intent,
    original: Option<String>,
    name: String,
    value: Value,
    remove: bool,
}
const MISSING: &str = "새 값을 입력하거나 저장된 값을 유지하세요";
fn clear(v: &mut Value) {
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(clear),
        Value::Object(m) => m.values_mut().for_each(clear),
        _ => {}
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        clear(&mut self.value);
    }
}
fn transport(http: bool) -> Value {
    if http {
        json!({"type":"http","url":"","headers":[]})
    } else {
        json!({"type":"stdio","command":"","args":[],"env":[]})
    }
}
impl Editor {
    pub(super) fn new(name: Option<&str>, value: Option<Value>) -> Self {
        let mut value =
            value.unwrap_or_else(|| json!({"enabled":true,"transport":transport(true)}));
        let t = &mut value["transport"];
        if let Some(old) = name {
            for kind in ["headers", "env"] {
                if let Some(vars) = t.get_mut(kind).and_then(Value::as_array_mut) {
                    for v in vars.iter_mut().filter(|v| v["valueRedacted"] == true) {
                        v["storedAs"] = json!({"server":old,"variable":v["name"]});
                    }
                }
            }
            if t["oauth"]["clientSecret"]["valueRedacted"] == true {
                t["oauth"]["clientSecret"]["storedAs"] = json!({"server":old});
            }
        }
        Self {
            original: name.map(String::from),
            name: name.unwrap_or("").to_string(),
            value,
            remove: false,
            intent: Intent::default(),
        }
    }
    fn patch(&self, scope: &Value) -> Result<Value, AgentError> {
        let mut entries = json!({});
        if let Some(original) = &self.original {
            entries[original] = Value::Null;
        }
        let name = self.name.trim();
        if name.is_empty() {
            return Err(AgentError::MissingName);
        }
        if self.original.as_deref() != Some(name)
            && scope["mcpServers"][name]["transport"].is_object()
        {
            return Err(AgentError::DuplicateName);
        }
        let mut config = self.value.clone();
        let t = &mut config["transport"];
        if let Some(client) = t.get_mut("oauth") {
            for k in ["issuer", "tokenEndpoint"] {
                if s(client, k).trim().is_empty() {
                    client.as_object_mut().unwrap().remove(k);
                }
            }
            if client["clientSecret"]["valueRedacted"] != true
                && s(&client["clientSecret"], "value").is_empty()
            {
                client.as_object_mut().unwrap().remove("clientSecret");
            }
        }
        entries[name] = config;
        Ok(json!({"mcpServers":entries}))
    }
}
fn checkbox_changed(ui: &mut Ui, field: &mut Value, key: &str, label: &str) -> bool {
    let before = field[key].as_bool();
    forms::checkbox(ui, field, key, label);
    before != field[key].as_bool()
}
fn secret(ui: &mut Ui, field: &mut Value, hint: &str) -> bool {
    let mut changed = false;
    let w = ui.available_width();
    let protected = field["sensitive"] == true;
    let saved = field["valueRedacted"] == true;
    if !field["value"].is_string() {
        field["value"] = json!("");
    }
    if let Value::String(v) = &mut field["value"] {
        let mut out = egui::TextEdit::singleline(v)
            .password(protected)
            .hint_text(if saved {
                tr(
                    "Leave blank to keep the saved value, or type to replace it.",
                    MISSING,
                )
            } else {
                hint
            })
            .margin(egui::Margin::symmetric(8, 6))
            .desired_width(w)
            .char_limit(65536)
            .show(ui);
        changed |= out.response.changed();
        if protected {
            out.state.clear_undoer();
            out.state.store(ui.ctx(), out.response.id);
        }
    }
    if saved
        && ui
            .small_button(tr("Clear saved value", "저장된 값 지우기"))
            .clicked()
    {
        changed = true;
        field["valueRedacted"] = json!(false);
        field.as_object_mut().unwrap().remove("storedAs");
    }
    changed
}
fn variables(ui: &mut Ui, t: &mut Value, http: bool) -> bool {
    let mut changed = false;
    let key = if http { "headers" } else { "env" };
    ui.horizontal_wrapped(|ui| {
        ui.strong(if http {
            tr("HTTP headers", "HTTP 헤더")
        } else {
            tr("Environment variables", "환경 변수")
        });
        if button(ui, Icon::Plus, tr("Add entry", "항목 추가"), false).clicked() {
            changed = true;
            if !t[key].is_array() {
                t[key] = json!([]);
            }
            t[key]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"","sensitive":true,"value":""}));
        }
    });
    let mut delete = None;
    let Some(fields) = t.get_mut(key).and_then(Value::as_array_mut) else {
        return changed;
    };
    for (i, field) in fields.iter_mut().enumerate() {
        ui.push_id((key, i), |ui| {
            ui.horizontal_wrapped(|ui| {
                changed |= text(
                    ui,
                    field,
                    "name",
                    if http { "Authorization" } else { "API_KEY" },
                    192.,
                )
                .changed();
                let name = s(field, "name").to_lowercase();
                let required = http
                    && matches!(
                        name.as_str(),
                        "authorization" | "cookie" | "x-api-key" | "api-key"
                    );
                if required {
                    changed |= field["sensitive"] != true;
                    field["sensitive"] = json!(true);
                }
                ui.add_enabled_ui(!required && field["valueRedacted"] != true, |ui| {
                    changed |= checkbox_changed(ui, field, "sensitive", tr("Encrypt", "암호화"));
                });
                if button(ui, Icon::Close, tr("Remove", "삭제"), false).clicked() {
                    delete = Some(i);
                }
            });
            changed |= secret(
                ui,
                field,
                tr(
                    "Value or environment variable reference",
                    "값 또는 환경 변수 참조",
                ),
            );
            ui.add_space(6.);
        });
    }
    if let Some(i) = delete {
        changed = true;
        clear(&mut fields.remove(i));
    }
    changed
}
fn endpoint(ui: &mut Ui, t: &mut Value) -> bool {
    let mut changed = false;
    changed |= text(ui, t, "url", "https://example.com/mcp", f32::INFINITY).changed();
    ui.add_space(5.);
    changed |= variables(ui, t, true);
    ui.separator();
    let mut oauth = t["oauth"].is_object();
    if ui
        .checkbox(
            &mut oauth,
            tr(
                "Use a registered OAuth client",
                "등록된 OAuth 클라이언트 사용",
            ),
        )
        .changed()
    {
        changed = true;
        if oauth {
            t["oauth"] = json!({"clientId":"","clientSecret":{"value":"","sensitive":true}});
        } else if let Some(mut old) = t.as_object_mut().unwrap().remove("oauth") {
            clear(&mut old);
        }
    }
    if oauth {
        let auth = &mut t["oauth"];
        changed |= text(
            ui,
            auth,
            "clientId",
            tr("Client ID", "클라이언트 ID"),
            f32::INFINITY,
        )
        .changed();
        auth["clientSecret"]["sensitive"] = json!(true);
        changed |= secret(
            ui,
            &mut auth["clientSecret"],
            tr("Client secret (optional)", "클라이언트 시크릿 (선택)"),
        );
        changed |= text(
            ui,
            auth,
            "issuer",
            tr("Issuer URL (optional)", "발급자 URL (선택)"),
            f32::INFINITY,
        )
        .changed();
        changed |= text(
            ui,
            auth,
            "tokenEndpoint",
            tr(
                "Token endpoint URL (optional)",
                "토큰 엔드포인트 URL (선택)",
            ),
            f32::INFINITY,
        )
        .changed();
        caption(
            ui,
            tr(
                "Before sending a secret to another origin, enter the trusted issuer and token endpoint URLs yourself.",
                "시크릿을 다른 출처로 보낼 때는 신뢰하는 발급자와 토큰 주소를 직접 지정하세요.",
            ),
        );
    }
    changed
}
fn process(ui: &mut Ui, t: &mut Value) -> bool {
    let mut changed = false;
    caption(
        ui,
        tr(
            "This program runs on your computer. Only save commands and arguments you trust.",
            "이 프로그램은 컴퓨터에서 실행됩니다. 신뢰하는 명령과 인수만 저장하세요.",
        ),
    );
    changed |= text(
        ui,
        t,
        "command",
        tr("Executable or absolute path", "실행 파일 또는 절대 경로"),
        f32::INFINITY,
    )
    .changed();
    if !t["args"].is_array() {
        t["args"] = json!([]);
    }
    let args = t["args"].as_array_mut().unwrap();
    let mut delete = None;
    for (i, arg) in args.iter_mut().enumerate() {
        if let Value::String(v) = arg {
            ui.horizontal(|ui| {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(v)
                            .hint_text(tr("Argument", "인수"))
                            .desired_width((ui.available_width() - 80.).max(60.)),
                    )
                    .changed();
                if button(ui, Icon::Close, "", false).clicked() {
                    delete = Some(i);
                }
            });
        }
    }
    if let Some(i) = delete {
        changed = true;
        args.remove(i);
    }
    if button(ui, Icon::Plus, tr("Add argument", "인수 추가"), false).clicked() {
        changed = true;
        args.push(json!(""));
    }
    changed |= variables(ui, t, false);
    changed
}

impl App {
    pub(in crate::settings::agents) fn server_editor(&mut self, ui: &mut Ui, busy: bool) {
        if !self.editor_current() {
            self.settings.agents.editor = None;
            self.settings.agents.error = None;
            return;
        }
        let clock = self.jobs.provider_clock();
        let ready = !busy && self.editor_ready(clock);
        let state = &mut self.settings.agents;
        let edit = state.editor.as_mut().unwrap();
        edit.begin(ui, clock, ready);
        let mut action = None;
        ui.add_enabled_ui(!busy,|ui|{
            ui.horizontal_wrapped(|ui|{
                if button(ui,Icon::Back,tr("Back to list", "목록"),false).clicked(){action=Some(Action::Back);}
                ui.strong(if edit.original.is_some(){tr("Edit MCP server", "MCP 서버 편집")}else{tr("Add an MCP server", "MCP 서버 추가")});
                chip(ui,if state.scope==Scope::All{tr("All projects", "전체")}else{tr("This project", "이 프로젝트")},muted());
            });
            let mut changed=false;
            card(ui,|ui|{
                ui.horizontal_wrapped(|ui|{
                    changed |= ui.add(egui::TextEdit::singleline(&mut edit.name).hint_text(tr("Server name", "서버 이름")).char_limit(48).desired_width(205.)).changed();
                    changed |= checkbox_changed(ui,&mut edit.value,"enabled",tr("Enabled", "사용"));
                });
                caption(ui,tr("Use lowercase letters, digits, - and _, starting with a letter.", "영문 소문자로 시작하는 이름을 사용하세요. 숫자, 하이픈, 밑줄을 포함할 수 있습니다."));
                let t=&mut edit.value["transport"];
                let original=t["type"]=="http";
                let mut http=original;
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(&mut http,true,"HTTP");
                    ui.selectable_value(&mut http,false,tr("Local command (stdio)", "로컬 명령 (stdio)"));
                });
                if http!=original{changed=true;clear(t);*t=transport(http);}
                ui.add_space(4.);
                changed |= if http{endpoint(ui,t)}else{process(ui,t)};
                caption(ui,tr("Use \x24{NAME} to reference an environment variable. Enter secrets only in encrypted fields.", "환경 변수 참조는 \x24{NAME} 형식으로 작성하세요. 비밀 값은 암호화한 항목에만 넣으세요."));
            });
            if changed{edit.edited();}
            if edit.stale(){
                caption(ui,tr("This server changed. Go back and reopen the editor.", "서버가 변경됐습니다. 목록으로 돌아가 편집기를 다시 여세요."));
            }
            let policy=Policy::from_config(&self.config);
            let locked=lock_note(ui,edit.lock(policy,!edit.remove));
            ui.push_id(("mcp-server-actions",edit.remove),|ui|ui.horizontal_wrapped(|ui|{
                let mut pick=|next|action=Some(if action.is_some(){Action::Cancel}else{next});
                if edit.remove{
                    ui.colored_label(error_color(),tr("Remove this server and its saved values?", "이 서버와 저장된 값을 삭제할까요?"));
                    if edit.intent.clicked(ui.add_enabled(ready&&!locked,egui::Button::new(tr("Remove server", "서버 삭제")))){pick(Action::ConfirmRemove);}
                    if ui.button(tr("Cancel", "취소")).clicked(){pick(Action::Cancel);}
                }else{
                    if edit.intent.clicked(ui.add_enabled_ui(ready&&!locked,|ui|primary(ui,Icon::Check,tr("Save", "저장"))).inner){pick(Action::Save);}
                    if button(ui,Icon::Back,tr("Cancel", "취소"),false).clicked(){pick(Action::Back);}
                    if edit.original.is_some()&&edit.intent.clicked(ui.add_enabled(ready&&edit.lock(policy,false).is_none(),egui::Button::new(tr("Remove", "삭제")))){pick(Action::BeginRemove);}
                }
            }));
        });
        let Some(action) = action else { return };
        if action == Action::Back {
            state.editor = None;
            state.error = None;
            return;
        }
        if action == Action::Cancel || busy || !self.editor_ready(clock) {
            self.settings.agents.editor.as_mut().unwrap().retire();
            return;
        }
        let state = &mut self.settings.agents;
        let edit = state.editor.as_mut().unwrap();
        let confirming = edit.remove;
        edit.edited();
        if confirming != (action == Action::ConfirmRemove)
            || edit
                .lock(Policy::from_config(&self.config), action == Action::Save)
                .is_some()
        {
            return;
        }
        let patch = match action {
            Action::BeginRemove => {
                edit.remove = edit.original.is_some();
                return;
            }
            Action::ConfirmRemove => {
                let Some(old) = &edit.original else { return };
                json!({"mcpServers":{(old):null}})
            }
            Action::Save => {
                let scope = scoped(&self.config["settings"], &self.project, state.scope);
                match edit.patch(&scope) {
                    Err(e) => {
                        state.error = Some(e);
                        return;
                    }
                    Ok(patch) => patch,
                }
            }
            Action::Back | Action::Cancel => return,
        };
        if self.jobs.provider_catalog_ready(clock) {
            state.candidates = false;
            self.save_agent_patch(patch);
        }
    }

    pub(in crate::settings::agents) fn import_servers(&mut self, ui: &mut Ui) {
        let t = &mut self.settings.agents;
        caption(
            ui,
            tr(
                "Servers found in provider settings. Existing secrets are not imported. Review the settings before saving.",
                "제공자 설정에서 찾은 서버입니다. 기존 비밀 값은 가져오지 않습니다. 저장하기 전에 설정을 확인하세요.",
            ),
        );
        if self.jobs.busy(Job::Agent(Scan)) {
            ui.spinner();
            return;
        }
        if rows(&t.scan, "servers").is_empty() {
            ui.label(tr("No servers to import.", "가져올 서버가 없습니다."));
        }
        for (index, item) in rows(&t.scan, "servers").iter().enumerate() {
            let name = s(item, "name");
            if !name.to_lowercase().contains(&t.query.to_lowercase()) {
                continue;
            }
            ui.push_id(index, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(name);
                        for entry in rows(item, "sources") {
                            chip(ui, s(entry, "driver"), muted());
                        }
                        if item["transport"].is_object() {
                            if button(ui, Icon::Plus, tr("Review", "검토"), false).clicked() {
                                let mut edit = Editor::new(
                                    None,
                                    Some(json!({"enabled":false,"transport":item["transport"]})),
                                );
                                edit.name = name.to_owned();
                                t.editor = Some(edit);
                            }
                        } else {
                            ui.label(tr("Unsupported transport", "지원되지 않는 전송 방식"));
                        }
                    });
                    let transport = &item["transport"];
                    ui.monospace(if transport["type"] == "http" {
                        s(transport, "url")
                    } else {
                        s(transport, "command")
                    });
                    if !rows(item, "valuesToEnter").is_empty() {
                        ui.label(message!(
                            "Values to enter: {}",
                            "직접 입력할 값  {}",
                            rows(item, "valuesToEnter")
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    if !rows(item, "dropped").is_empty() {
                        ui.label(message!(
                            "Settings not imported: {}",
                            "가져오지 않는 설정  {}",
                            item["dropped"]
                        ));
                    }
                })
            });
        }
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn test_mcp_form(&mut self) {
        self.settings.agents.editor = Some(Editor::new(
            None,
            Some(json!({"enabled":false,
            "transport":{"type":"http","url":"https://example.org/mcp","headers":[{"name":"Authorization","value":"","sensitive":true}]}})),
        ));
        self.bind_server_editor(0);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_redacted_credentials_when_renaming() {
        let mut edit = Editor::new(
            Some("old"),
            Some(
                json!({"enabled":true,"transport":{"type":"stdio","command":"fixture","args":[],
            "env":[{"name":"KEY","value":"","valueRedacted":true,"sensitive":true}]}}),
            ),
        );
        edit.name = "new".into();
        edit.value["transport"]["env"][0]["name"] = json!("KEY2");
        let patch = edit.patch(&Value::Null).unwrap();
        assert_eq!(
            patch["mcpServers"]["new"]["transport"]["env"][0]["storedAs"],
            json!({"server":"old","variable":"KEY"})
        );
        assert_eq!(patch["mcpServers"]["old"], Value::Null);
    }
    #[test]
    fn only_changes_selected_project() {
        let config = json!({"projectSettingsOverrides":{"a":{"mcpServers":{"one":{"enabled":true}},"x":4},"b":{"x":3}}});
        let patch = project_patch(
            &config,
            "a",
            Scope::Project,
            json!({"mcpServers":{"one":null,"new":{"enabled":true}}}),
        );
        assert_eq!(
            patch,
            json!({"projectSettingsOverrides":{"a":{"mcpServers":{"new":{"enabled":true}},"x":4}}})
        );
    }
}
