use super::*;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Source {
    tab: usize,
    providers: Value,
    trackers: Value,
    lookup: Value,
    access: Value,
    starred: bool,
    clones: Value,
    last_clones: Option<Instant>,
    account: Value,
    form: Value,
    login: Value,
    bind: Value,
    secret: String,
    folder: PathBuf,
    handoff: String,
}
impl Source {
    pub(super) fn clear_secrets(&mut self) {
        self.secret.clear();
        self.login = Value::Null;
    }
    pub(super) fn project_changed(&mut self) {
        self.bind = Value::Null;
        self.handoff.clear();
        self.clear_secrets();
    }
}
fn option(v: &Value, key: &str) -> String {
    s(&v[key], "value").to_owned()
}
fn title(repo: &str) -> &str {
    repo.trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".git")
}
fn account_key(v: &Value) -> String {
    format!("{}:{}", s(v, "tracker"), s(v, "accountId"))
}

impl App {
    pub(super) fn load_source(&mut self) {
        self.fetch(Task::Discovery, "server.discoverSourceControl", json!({}));
        self.fetch(Task::Trackers, "issueTrackers.list", json!({}));
        self.fetch(Task::Clones, "subscribeProjectClones", json!({}));
        let data = &mut self.forge.source;
        if data.folder.as_os_str().is_empty() {
            data.folder = PathBuf::from(s(&self.config, "newProjectsRoot"));
        }
        if !data.form.is_object() {
            data.form = json!({"provider":"github","protocol":"https","visibility":"private","remoteName":"origin"});
        }
    }
    pub(super) fn receive_source(&mut self, task: Task, v: Value) {
        let f = &mut self.forge.source;
        match task {
            Task::Discovery => f.providers = v,
            Task::Trackers => {
                f.trackers = v;
                let pid = &self.forge.project;
                f.bind = if f.trackers["accountBindings"][pid].is_object() {
                    f.trackers["accountBindings"][pid].clone()
                } else {
                    f.trackers["bindings"][pid].clone()
                };
            }
            Task::Connect | Task::Bind => {
                f.account = Value::Null;
                f.clear_secrets();
                self.forge.notice =
                    Banner::Local("Connection settings saved.", "연결 설정을 저장했습니다.");
                self.fetch(Task::Trackers, "issueTrackers.list", json!({}));
            }
            Task::Clone | Task::CloneAction => {
                if task == Task::Clone {
                    f.handoff = s(&v, "projectId").into();
                    f.form["repository"] = json!("");
                    f.lookup = Value::Null;
                }
                self.fetch(Task::Clones, "subscribeProjectClones", json!({}));
            }
            Task::Clones => {
                f.clones = v;
                if !f.handoff.is_empty()
                    && f.clones.as_array().is_some_and(|list| {
                        list.iter()
                            .any(|v| v["projectId"] == f.handoff && v["phase"] == "done")
                    })
                {
                    let project = std::mem::take(&mut f.handoff);
                    self.pending_sync = true;
                    self.create(project);
                }
            }
            Task::Lookup => {
                f.lookup = v;
                f.starred = false;
                let args = json!({"provider":f.lookup["provider"],"repository":f.lookup["nameWithOwner"],"host":source_host(&f.lookup)});
                self.fetch(Task::Star, "sourceControl.starred", args.clone());
                self.fetch(Task::Access, "sourceControl.appAccess", args);
            }
            Task::Access => f.access = v,
            Task::Star => f.starred = v == true,
            Task::Publish => {
                self.forge.notice = if v["status"] == "pushed" {
                    Banner::Local(
                        "Remote repository created and changes pushed.",
                        "원격 저장소를 만들고 푸시했습니다.",
                    )
                } else {
                    Banner::Local(
                        "Remote added. Check the push status.",
                        "원격 저장소를 추가했습니다. 푸시 상태를 확인하세요.",
                    )
                };
                f.lookup = v["repository"].clone();
                self.git_refresh();
            }
            Task::SignIn => {
                f.login = v;
                self.forge.waiting_for_account = true;
                self.fetch(
                    Task::Wait,
                    "sourceControl.signInWait",
                    json!({"provider":"github","host":"github.com"}),
                );
            }
            Task::Wait => {
                self.forge.waiting_for_account = false;
                f.login = Value::Null;
                self.forge.notice = Banner::SignedIn(s(&v, "account").to_owned());
                self.fetch(Task::Discovery, "server.discoverSourceControl", json!({}));
            }
            Task::Cancel => self.forge.waiting_for_account = false,
            _ => {}
        }
    }
    pub(super) fn cancel_sign_in(&mut self) {
        self.forge.waiting_for_account = false;
        self.forge.source.login = Value::Null;
        self.fetch(
            Task::Cancel,
            "sourceControl.signInCancel",
            json!({"provider":"github","host":"github.com"}),
        );
    }
    pub(super) fn source_view(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (idx, title) in ["복제", "게시", "소스 제어", "이슈 계정"]
                .iter()
                .enumerate()
            {
                if ui
                    .selectable_value(&mut self.forge.source.tab, idx, *title)
                    .changed()
                {
                    self.forge.loading_error.clear();
                    self.forge.notice.clear();
                    self.forge.source.secret.clear();
                }
            }
        });
        ui.add_space(9.);
        ScrollArea::vertical()
            .id_salt(("sources", self.forge.source.tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(800.));
                match self.forge.source.tab {
                    0 => {
                        self.repository_form(ui, false);
                        self.clone_rows(ui);
                    }
                    1 => self.repository_form(ui, true),
                    2 => self.source_accounts(ui),
                    _ => self.tracker_accounts(ui),
                }
            });
    }
    fn repository_form(&mut self, ui: &mut Ui, publish: bool) {
        let project = rows(&self.shell, "projects")
            .iter()
            .find(|v| v["id"] == self.forge.project)
            .cloned()
            .unwrap_or_default();
        let busy = self.fetching(Task::Clone) || self.fetching(Task::Publish);
        ui.label(
            RichText::new(if publish {
                "새 원격 저장소 만들기"
            } else {
                "저장소 복제"
            })
            .size(20.)
            .strong(),
        );
        if publish {
            ui.weak(format!(
                "{}   ·   {}",
                s(&project, "title"),
                s(&project, "workspaceRoot")
            ));
        }
        ui.add_space(6.);
        card(ui, |ui| {
            let f = &mut self.forge.source;
            let mut provider = s(&f.form, "provider").to_owned();
            ui.horizontal_wrapped(|ui| {
                for (key, label) in [
                    ("github", "GitHub"),
                    ("gitlab", "GitLab"),
                    ("forgejo", "Forgejo"),
                ] {
                    ui.selectable_value(&mut provider, key.to_owned(), label);
                }
                if !publish {
                    ui.selectable_value(&mut provider, "url".into(), "URL · 로컬 경로");
                }
            });
            if provider == "url" && publish {
                provider = "github".into();
            }
            if f.form["provider"] != provider {
                f.form["provider"] = json!(provider);
                f.lookup = Value::Null;
            }
            let url = provider == "url";
            caption(
                ui,
                if url {
                    "주소 또는 열린 프로젝트 경로"
                } else {
                    "소유자 및 저장소"
                },
            );
            if text(
                ui,
                &mut f.form,
                "repository",
                if url {
                    "https://… · git@… · /…"
                } else {
                    "owner/repository"
                },
                f32::INFINITY,
            )
            .changed()
            {
                f.lookup = Value::Null;
            }
            let repo = s(&f.form, "repository").trim().to_string();
            let mut body = if url {
                json!({"remoteUrl":repo})
            } else {
                json!({"provider":provider,"repository":repo})
            };
            if !url {
                ui.horizontal_wrapped(|ui| {
                    for (key, label) in [("https", "HTTPS"), ("ssh", "SSH")] {
                        if ui
                            .selectable_label(f.form["protocol"] == key, label)
                            .clicked()
                        {
                            f.form["protocol"] = json!(key);
                        }
                    }
                });
                body["protocol"] = f.form["protocol"].clone();
            }
            let mut submit = false;
            let mut lookup = false;
            let mut star = None;
            let confirm = if publish {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, "공개 범위");
                    for (key, label) in [("private", "비공개"), ("public", "공개")] {
                        if ui
                            .selectable_label(f.form["visibility"] == key, label)
                            .clicked()
                        {
                            f.form["visibility"] = json!(key);
                        }
                    }
                });
                caption(ui, "Git 원격 이름");
                text(ui, &mut f.form, "remoteName", "origin", 180.);
                body["cwd"] = project["workspaceRoot"].clone();
                body["visibility"] = f.form["visibility"].clone();
                body["remoteName"] = f.form["remoteName"].clone();
                format!(
                    "{repo} 저장소를 {}로 만들고 현재 브랜치를 푸시할까요?",
                    if body["visibility"] == "public" {
                        "공개"
                    } else {
                        "비공개"
                    }
                )
            } else {
                caption(ui, "저장 위치");
                ui.horizontal_wrapped(|ui| {
                    if button(ui, Icon::Folder, "폴더 선택", false).clicked()
                        && let Some(dir) = rfd::FileDialog::new().pick_folder()
                    {
                        match self.jobs.workspace.select_clone_parent(dir) {
                            Ok(path) => f.folder = path,
                            Err(err) => self.forge.loading_error = Banner::Raw(err.to_string()),
                        }
                    }
                    ui.weak(f.folder.display().to_string());
                });
                let name = title(&repo);
                text(
                    ui,
                    &mut f.form,
                    "title",
                    if name.is_empty() {
                        "폴더 이름"
                    } else {
                        name
                    },
                    f32::INFINITY,
                );
                let dir = if s(&f.form, "title").trim().is_empty() {
                    name
                } else {
                    s(&f.form, "title").trim()
                };
                if !matches!(dir, "" | "." | "..") && !dir.contains(['/', '\\']) {
                    body["projectId"] = json!(id());
                    body["title"] = json!(dir);
                    body["destinationPath"] = json!(f.folder.join(dir));
                    body["createdAt"] = json!(chrono::Utc::now().to_rfc3339());
                }
                String::new()
            };
            ui.add_space(7.);
            ui.horizontal_wrapped(|ui| {
                if !url && !publish {
                    lookup = ui
                        .add_enabled(repo.contains('/'), egui::Button::new("저장소 조회"))
                        .clicked();
                }
                let valid = !repo.is_empty()
                    && (publish && repo.contains('/')
                        || !publish && body["destinationPath"].is_string());
                submit = ui
                    .add_enabled(
                        valid && !busy,
                        egui::Button::new(
                            RichText::new(if publish {
                                "게시 검토"
                            } else {
                                "복제 시작"
                            })
                            .strong()
                            .color(egui::Color32::WHITE),
                        )
                        .fill(accent_color()),
                    )
                    .clicked();
                if busy {
                    ui.spinner();
                }
            });
            if f.lookup.is_object() {
                ui.separator();
                ui.horizontal_wrapped(|ui|{
                    link(ui,s(&f.lookup,"nameWithOwner"),s(&f.lookup,"url"));
                    if f.access["status"]=="covered"{badge(ui,"approved");}
                    if f.starred{ui.weak("즐겨찾기 등록됨");}
                    else if ui.small_button("즐겨찾기 추가").clicked(){star=Some(json!({"provider":f.lookup["provider"],"host":source_host(&f.lookup),"repository":f.lookup["nameWithOwner"]}));}
                });
            }
            if lookup {
                self.fetch(Task::Lookup, "sourceControl.lookupRepository", body.clone());
            }
            if let Some(args) = star {
                self.fetch(Task::Star, "sourceControl.star", args);
            }
            if submit {
                self.forge.loading_error.clear();
                if publish {
                    self.propose_forge("sourceControl.publishRepository", body, confirm);
                } else {
                    self.fetch(Task::Clone, "projectClone.start", body);
                }
            }
        });
    }
    fn clone_rows(&mut self, ui: &mut Ui) {
        let tasks = self
            .forge
            .source
            .clones
            .as_array()
            .cloned()
            .unwrap_or_default();
        if tasks.is_empty() {
            return;
        }
        caption(ui, "최근 복제");
        let running = tasks.iter().any(|v| v["phase"] == "running");
        if running {
            ui.ctx().request_repaint_after(Duration::from_millis(350));
            if !self.fetching(Task::Clones)
                && self
                    .forge
                    .source
                    .last_clones
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(350))
            {
                self.forge.source.last_clones = Some(Instant::now());
                self.fetch(Task::Clones, "subscribeProjectClones", json!({}));
            }
        }
        for v in tasks.iter().take(20) {
            card(ui, |ui| {
                ui.strong(s(v, "remoteUrl"));
                ui.weak(s(v, "destinationPath"));
                let args = fields(v, &["projectId"]);
                match s(v, "phase") {
                    "running" => {
                        let progress = v["percent"].as_f64().unwrap_or(0.) as f32 / 100.;
                        let stage = match s(v, "stage") {
                            "counting" => "개체 계산",
                            "receiving" => "다운로드",
                            "resolving" => "변경 적용",
                            "checkout" => "체크아웃",
                            _ => "연결 중",
                        };
                        ui.add(egui::ProgressBar::new(progress).animate(true).text(stage));
                        if v["stalled"] == true {
                            ui.weak("응답을 기다리는 중");
                        }
                        if ui.button("중지").clicked() {
                            self.fetch(Task::CloneAction, "projectClone.cancel", args);
                        }
                    }
                    "done" => {
                        if ui.button("프로젝트 열기").clicked() {
                            self.create(s(v, "projectId").into());
                        }
                    }
                    _ => {
                        ui.colored_label(error_color(), v["error"].as_str().unwrap_or("중단함"));
                        if ui.button("재시도").clicked() {
                            self.forge.source.handoff = s(v, "projectId").into();
                            self.fetch(Task::CloneAction, "projectClone.retry", args);
                        }
                    }
                }
            });
        }
    }

    fn source_accounts(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("도구 및 계정").size(20.).strong());
        if self.fetching(Task::Discovery) {
            ui.spinner();
        }
        let data = self.forge.source.providers.clone();
        for item in rows(&data, "versionControlSystems")
            .iter()
            .chain(rows(&data, "sourceControlProviders"))
        {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(s(item, "label"));
                    let account = option(&item["auth"], "account");
                    if !account.is_empty() {
                        chip(ui, &format!("@{account}"), success());
                    }
                    if item["status"] == "available" {
                        ui.weak(option(item, "version"));
                    } else {
                        ui.weak("설치되지 않음");
                    }
                    if item["appSignIn"] == true {
                        if self.forge.waiting_for_account {
                            if ui.button("로그인 중지").clicked() {
                                self.cancel_sign_in();
                            }
                        } else if ui
                            .add_enabled(
                                !self.fetching(Task::SignIn),
                                egui::Button::new("GitHub 연결"),
                            )
                            .clicked()
                        {
                            self.fetch(
                                Task::SignIn,
                                "sourceControl.signInStart",
                                json!({"provider":"github","host":"github.com"}),
                            );
                        }
                    }
                });
                if item["appSignIn"] == true && self.forge.source.login.is_object() {
                    let row = &self.forge.source.login;
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.code(s(row, "userCode"));
                        if ui.small_button("복사").clicked() {
                            ui.ctx().copy_text(s(row, "userCode").into());
                        }
                        link(ui, "기기 승인 열기", s(row, "verificationUri"));
                    });
                }
                if item["executable"].is_string() {
                    ui.weak(s(item, "executable"));
                }
                if item["status"] == "missing" {
                    ui.weak(s(item, "installHint"));
                }
            });
        }
        if ui.button("도구 다시 확인").clicked() {
            self.fetch(Task::Discovery, "server.discoverSourceControl", json!({}));
        }
    }
    fn tracker_accounts(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("이슈 계정").size(20.).strong());
        ui.weak("프로젝트에 연결한 팀의 이슈와 Git 저장소 이슈를 함께 표시합니다.");
        let snapshot = self.forge.source.trackers.clone();
        let accounts = rows(&snapshot, "trackers")
            .iter()
            .chain(rows(&snapshot, "accounts"))
            .collect::<Vec<_>>();
        if self.fetching(Task::Trackers) {
            ui.spinner();
        }
        for v in &accounts {
            let key = account_key(v);
            ui.push_id(&key,|ui|card(ui,|ui|{
                ui.horizontal_wrapped(|ui|{
                    ui.strong(s(v,"displayName"));
                    if v["connected"]==true{
                        chip(ui,s(v,"account"),success());ui.weak(s(v,"workspace"));
                    }else{ui.weak("연결 안 됨");}
                    if ui.button(if v["connected"]==true{"키 변경"}else{"계정 연결"}).clicked(){
                        self.forge.source.secret.clear();self.forge.source.account=(*v).clone();
                    }
                    if v["connected"]==true{
                        if v["accountId"].is_null()&&ui.button("계정 추가").clicked(){
                            self.forge.source.secret.clear();
                            self.forge.source.account=json!({"tracker":v["tracker"],"credential":v["credential"],"fields":{},"addAccount":true});
                        }
                        if ui.button("연결 해제").clicked(){
                            let args=extend(fields(v,&["tracker","accountId"]),json!({"token":null}));
                            self.propose_forge("issueTrackers.connect",args,format!("{} 계정의 저장된 키와 프로젝트 연결을 삭제할까요?",s(v,"account")));
                        }
                    }
                });
                if v["detail"].is_string(){ui.colored_label(error_color(),s(v,"detail"));}
                if account_key(&self.forge.source.account)!=key{return;}
                let f=&mut self.forge.source;
                let record=&mut f.account;
                for field in rows(&v["credential"],"fields"){
                    caption(ui,s(field,"label"));
                    text(ui,&mut record["fields"],s(field,"key"),s(field,"placeholder"),f32::INFINITY);
                }
                caption(ui,s(&v["credential"],"label"));
                ui.add(egui::TextEdit::singleline(&mut f.secret).password(true).desired_width(f32::INFINITY));
                ui.horizontal_wrapped(|ui|{
                    link(ui,"키 발급 안내",s(&v["credential"],"helpUrl"));
                });
                let mut submit=false;
                ui.horizontal_wrapped(|ui|{
                    submit=ui.add_enabled(!f.secret.trim().is_empty()&&!self.jobs.busy(Job::Forge(Task::Connect)),egui::Button::new("검증 후 연결")).clicked();
                    if ui.button("취소").clicked(){f.account=Value::Null;f.secret.clear();}
                });
                if submit{
                    let args=extend(fields(&f.account,&["tracker","accountId","addAccount","fields"]),json!({"token":f.secret.trim()}));
                    f.secret.clear();self.fetch(Task::Connect,"issueTrackers.connect",args);
                }
            }));
        }
        ui.add_space(10.);
        if !accounts.iter().any(|a| a["connected"] == true) {
            return;
        }
        let project = &self.forge.project;
        let current = if snapshot["accountBindings"][project].is_object() {
            &snapshot["accountBindings"][project]
        } else {
            &snapshot["bindings"][project]
        };
        caption(ui, "선택한 프로젝트의 이슈 범위");
        let mut action = None;
        card(ui, |ui| {
            let bind = &mut self.forge.source.bind;
            for account in accounts.into_iter().filter(|v| v["connected"] == true) {
                let selected = account_key(account) == account_key(bind);
                let label = format!(
                    "{}   ·   {}   {}",
                    s(account, "displayName"),
                    s(account, "account"),
                    s(account, "workspace")
                );
                if ui.selectable_label(selected, label).clicked() && !selected {
                    *bind = fields(account, &["tracker", "accountId"]);
                    bind["scope"] = account["scopes"][0]["key"].clone();
                }
                if selected {
                    let mut extra = rows(bind, "additionalScopes").to_vec();
                    egui::ComboBox::from_id_salt("default-issue-scope")
                        .selected_text(s(bind, "scope"))
                        .width(210.)
                        .show_ui(ui, |ui| {
                            for v in rows(account, "scopes") {
                                if ui
                                    .selectable_label(
                                        v["key"] == bind["scope"],
                                        format!("{} · {}", s(v, "key"), s(v, "name")),
                                    )
                                    .clicked()
                                {
                                    bind["scope"] = v["key"].clone();
                                }
                            }
                        });
                    extra.retain(|k| k != &bind["scope"]);
                    ui.collapsing("추가 팀 또는 프로젝트", |ui| {
                        for scope in rows(account, "scopes")
                            .iter()
                            .filter(|v| v["key"] != bind["scope"])
                        {
                            let mut on = extra.contains(&scope["key"]);
                            if ui
                                .checkbox(
                                    &mut on,
                                    format!("{} · {}", s(scope, "key"), s(scope, "name")),
                                )
                                .changed()
                            {
                                if on {
                                    extra.push(scope["key"].clone());
                                } else {
                                    extra.retain(|k| k != &scope["key"]);
                                }
                            }
                        }
                    });
                    bind["additionalScopes"] = Value::Array(extra);
                }
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        bind["scope"].is_string(),
                        egui::Button::new("프로젝트에 연결"),
                    )
                    .clicked()
                {
                    action = Some(bind.clone());
                }
                if current.is_object() && ui.button("연결 해제").clicked() {
                    action = Some(Value::Null);
                }
            });
        });
        if let Some(binding) = action {
            let input = extend(
                fields(current, &["accountId"]),
                json!({"projectId":project,"binding":binding}),
            );
            self.fetch(Task::Bind, "issueTrackers.bindProject", input);
        }
    }
}
fn source_host(v: &Value) -> &str {
    match s(v, "provider") {
        "gitlab" => "gitlab.com",
        "forgejo" => "codeberg.org",
        _ => "github.com",
    }
}
