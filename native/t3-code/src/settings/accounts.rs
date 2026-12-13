//! Provider usage, connector settings and manual account actions.
use super::*;
use crate::locale::{message, tr};
use forms::{card, date};
use zeroize::Zeroize;

#[derive(Default)]
pub struct Accounts {
    limits: bool,
    edit: Option<Source>,
    confirm: Value,
    notice: Option<Notice>,
    error: String,
    report: Option<String>,
    send: bool,
    result: Option<Notice>,
    modes: Option<ModeRead>,
}

// The server returns only { limits: [...] }; neither an absent reply nor
// another visit's empty list proves that the current folder is unrestricted.
#[derive(PartialEq)]
struct ModeOwner {
    environment: String,
    generation: u64,
    project: String,
    root: String,
    thread: String,
    cwd: String,
    instance: String,
    clock: (i64, u64),
}

struct ModeRead {
    owner: ModeOwner,
    serial: u64,
    reply: Option<Value>,
}

fn mode_driver<'a>(config: &'a Value, id: &str) -> Option<&'a str> {
    let mut matches = rows(config, "providers")
        .iter()
        .filter(|p| p["instanceId"] == id);
    let row = matches.next()?;
    let driver = row["driver"].as_str()?;
    let settings = &config["settings"];
    let entry = &settings["providerInstances"][id];
    if id.trim().is_empty()
        || driver.trim().is_empty()
        || matches.next().is_some()
        || entry
            .get("driver")
            .map_or((driver == "claudeAgent") != (id == "claudeAgent"), |d| {
                d != driver
            })
    {
        return None;
    }
    if driver == "claudeAgent" {
        let base = &settings["providers"][driver];
        if row["enabled"] != true
            || !settings.is_object()
            || [
                settings.get("providerInstances"),
                settings.get("providers"),
                settings["providerInstances"].get(id),
                settings["providers"].get(driver),
                entry.get("config"),
            ]
            .into_iter()
            .flatten()
            .any(|v| !v.is_object())
            || [entry, base]
                .iter()
                .any(|v| v.get("enabled").is_some_and(|e| e != true))
            || Policy::from_config(config).driver_denied(driver)
        {
            return None;
        }
    }
    Some(driver)
}

fn valid_mode_limits(data: &Value) -> bool {
    let Some(rules) = data.get("limits").and_then(Value::as_array) else {
        return false;
    };
    data.as_object().is_some_and(|fields| fields.len() == 1)
        && rules.len() <= 2
        && rules.iter().all(|rule| {
            rule.as_object().is_some_and(|fields| fields.len() == 2)
                && matches!(s(rule, "mode"), "auto" | "full-access")
                && matches!(
                    s(rule, "reason"),
                    "managed-settings" | "project-settings" | "user-settings"
                )
        })
        && (rules.len() != 2 || rules[0]["mode"] != rules[1]["mode"])
}

impl Accounts {
    fn receive_limits(&mut self, serial: u64, owner: Option<&ModeOwner>, data: Value) {
        let Some(read) = self.modes.as_mut() else {
            return;
        };
        if read.serial != serial || read.reply.is_some() {
            return;
        }
        if owner == Some(&read.owner) {
            // Preserve identified denials for blocked() even on an unfamiliar
            // response. Only a complete, known shape may enable a mode.
            read.reply = Some(data);
        } else {
            self.modes = None;
        }
    }

    fn limits_ready(&self, owner: Option<&ModeOwner>) -> bool {
        self.modes.as_ref().is_some_and(|read| {
            owner == Some(&read.owner) && read.reply.as_ref().is_some_and(valid_mode_limits)
        })
    }
}

#[cfg(test)]
mod mode_limits_tests;

// Render local copy in the current window language, even if it changed after
// a reply arrived. Never use server warnings, errors or IDs as translation keys.
enum Notice {
    Saved,
    Reset {
        english: &'static str,
        korean: &'static str,
        warning: String,
    },
    Sent(String),
    Error(String),
}

impl Notice {
    fn show(&self, ui: &mut Ui) {
        match self {
            Self::Saved => {
                ui.label(tr("Usage settings saved.", "사용량 설정을 저장했습니다."));
            }
            Self::Reset {
                english,
                korean,
                warning,
            } => {
                ui.label(format!("{} {warning}", tr(english, korean)));
            }
            Self::Sent(id) => {
                ui.label(message!("Sent · {id}", "전송 완료 · {id}"));
            }
            Self::Error(error) if !error.is_empty() => {
                ui.label(error);
            }
            Self::Error(_) => {}
        }
    }
}

impl Accounts {
    // The feedback draft can outlive focus on its field. A page shortcut
    // must not call leave() and discard it, or change a pending confirmation.
    pub(super) fn usage_tab(&self) -> Option<bool> {
        (self.edit.is_none()
            && self.confirm.is_null()
            && self.report.as_ref().is_none_or(String::is_empty)
            && !self.send)
            .then_some(self.limits)
    }

    pub(super) fn show_limits(&mut self) {
        self.limits = true;
    }

    pub fn leave(&mut self) {
        self.edit = None;
        self.confirm = Value::Null;
        self.limits = false;
        self.report = None;
        self.send = false;
    }
    pub fn reset_thread(&mut self) {
        self.report = None;
        self.send = false;
        self.result = None;
        self.modes = None;
    }
    pub fn blocked(&self, mode: &str) -> Option<&'static str> {
        let rule = rows(self.modes.as_ref()?.reply.as_ref()?, "limits")
            .iter()
            .find(|v| v["mode"] == mode)?;
        Some(match s(rule, "reason") {
            "managed-settings" => tr(
                "Your administrator blocked this mode.",
                "관리자 설정에서 차단한 모드입니다.",
            ),
            "user-settings" => tr(
                "Your Claude settings block this mode.",
                "Claude 사용자 설정에서 차단한 모드입니다.",
            ),
            "project-settings" => tr(
                "Project settings block this mode.",
                "프로젝트 설정에서 차단한 모드입니다.",
            ),
            _ => tr(
                "This mode is unavailable in the current folder.",
                "현재 폴더에서 사용할 수 없습니다.",
            ),
        })
    }
}

struct Source {
    id: String,
    existing: bool,
    config: Value,
    hidden: bool,
    value: String,
    reference: bool,
    remove: bool,
    clear: bool,
}
impl Drop for Source {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}
impl Source {
    fn open(key: &str, config: &Value) -> Self {
        let saved = config.is_object();
        let mut data = if saved {
            config.clone()
        } else {
            json!({"kind":"http","enabled":true,"url":"","label":""})
        };
        let reference = data["managementKey"].is_object();
        let hidden = data["managementKey"] == "••••••";
        if !reference {
            data["managementKey"] = json!({"provider":"","reference":""});
        }
        Self {
            id: if saved {
                key.into()
            } else {
                format!("usage-{}", &id()[..8])
            },
            config: data,
            hidden,
            existing: saved,
            reference,
            value: String::new(),
            remove: false,
            clear: false,
        }
    }
}

impl Source {
    fn draw(&mut self, ui: &mut Ui) -> Option<Value> {
        let mut save = None;
        card(ui, |ui| {
            heading(
                ui,
                if self.existing {
                    tr("Edit usage source", "사용량 서버 편집")
                } else {
                    tr("Add usage source", "사용량 서버 추가")
                },
            );
            ui.horizontal_wrapped(|ui| {
                for (name, kind) in [("HTTP", "http"), ("CLIProxy", "cliproxy")] {
                    if ui
                        .selectable_label(self.config["kind"] == kind, name)
                        .clicked()
                    {
                        self.config["kind"] = json!(kind);
                    }
                }
                forms::checkbox(ui, &mut self.config, "enabled", tr("Enabled", "사용"));
            });
            ui.add_space(6.);
            ui.label(tr("Display name", "표시 이름"));
            forms::text(
                ui,
                &mut self.config,
                "label",
                tr("e.g. Development team", "예. 개발팀"),
                f32::INFINITY,
            );
            ui.label(tr("Server URL", "서버 주소"));
            forms::text(ui, &mut self.config, "url", "https://…", f32::INFINITY);
            if self.config["kind"] == "cliproxy" {
                caption(
                    ui,
                    tr(
                        "Enter the management server URL and key to see usage for each connected account.",
                        "관리 서버 주소와 관리 키를 입력하세요. 연결된 계정별 사용량을 조회합니다.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr(
                        "Enter a URL that returns usage data in JSON v1 format. Local servers can use HTTP.",
                        "버전 1의 사용량 JSON을 반환하는 주소를 입력하세요. 로컬 서버는 HTTP를 사용할 수 있습니다.",
                    ),
                );
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Management key", "관리 키"));
                ui.checkbox(
                    &mut self.reference,
                    tr("Use a secret reference", "비밀 참조"),
                );
                if !self.reference && self.hidden {
                    ui.checkbox(&mut self.clear, tr("Delete saved key", "저장된 키 삭제"));
                }
            });
            if self.reference {
                forms::text(
                    ui,
                    &mut self.config["managementKey"],
                    "provider",
                    tr("Secret provider ID", "비밀 제공자 ID"),
                    f32::INFINITY,
                );
                forms::text(
                    ui,
                    &mut self.config["managementKey"],
                    "reference",
                    "op://…",
                    f32::INFINITY,
                );
            } else {
                ui.add(
                    egui::TextEdit::singleline(&mut self.value)
                        .password(true)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(9, 7))
                        .hint_text(if self.hidden && !self.clear {
                            tr(
                                "Leave blank to keep the saved key.",
                                "비워 두면 저장된 키를 유지합니다.",
                            )
                        } else {
                            tr("Management key", "관리 키")
                        }),
                );
            }
            ui.add_space(9.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(!s(&self.config, "url").trim().is_empty(), |ui| {
                        primary(ui, Icon::Check, tr("Save", "저장"))
                    })
                    .inner
                    .clicked()
                {
                    let mut data = self.config.clone();
                    if s(&data, "label").trim().is_empty() {
                        data.as_object_mut().unwrap().remove("label");
                    }
                    if !self.reference {
                        data["managementKey"] =
                            if self.value.is_empty() && self.hidden && !self.clear {
                                json!("••••••")
                            } else {
                                json!(self.value)
                            };
                    }
                    save = Some(data);
                }
                if self.existing
                    && ui
                        .button(if self.remove {
                            tr("Confirm deletion", "삭제 확인")
                        } else {
                            tr("Delete", "삭제")
                        })
                        .clicked()
                {
                    if self.remove {
                        save = Some(Value::Null);
                    } else {
                        self.remove = true;
                    }
                }
            });
        });
        save.map(|data| json!({"patch":{"usageLimitSources":{(self.id.clone()):data}}}))
    }
}

fn meter(ui: &mut Ui, limits: &Value) {
    for window in rows(limits, "windows") {
        let fraction =
            (window["usedPercent"].as_f64().unwrap_or_default() / 100.).clamp(0., 1.) as f32;
        let label = match s(window, "label") {
            "Session" => tr("Session", "세션"),
            "Weekly" => tr("Weekly", "주간"),
            "Monthly" => tr("Monthly", "월간"),
            "Extra usage" => tr("Extra usage", "추가 사용량"),
            other => other,
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(message!(
                "{label}  ·  {:.0}% used",
                "{label}  ·  {:.0}% 사용",
                100. * fraction
            ));
            if window["resetsAt"].is_string() {
                caption(
                    ui,
                    &message!("Resets {}", "{}에 초기화", date(&window["resetsAt"])),
                );
            }
        });
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_height(7.)
                .fill(if fraction >= 0.9 {
                    error_color()
                } else {
                    accent()
                }),
        );
        ui.add_space(4.);
    }
    if limits["zeroSpendCap"] == true {
        caption(
            ui,
            tr(
                "The extra spending limit is set to zero.",
                "추가 지출 한도가 0으로 설정되어 있습니다.",
            ),
        );
    }
    if let Some(reason) = limits["unavailable"]["reason"].as_str() {
        caption(
            ui,
            if reason == "probeFailed" {
                tr("Could not load usage.", "사용량을 불러오지 못했습니다.")
            } else {
                tr(
                    "This account does not report subscription usage.",
                    "이 계정은 구독 사용량을 제공하지 않습니다.",
                )
            },
        );
    } else if rows(limits, "windows").is_empty() && limits["needsUsageAccess"] != true {
        caption(
            ui,
            tr(
                "No limits to show. Refresh to check for updates.",
                "표시할 한도가 없습니다. 새로고침으로 최신 정보를 확인하세요.",
            ),
        );
    }
}

#[derive(Clone)]
enum Change {
    Refresh,
    Save(Value),
    Consume(Value),
    Edit(String, Value),
}
fn reset_options(
    ui: &mut Ui,
    credits: &Value,
    base: Value,
    allow: bool,
    confirm: &mut Value,
    action: &mut Option<Change>,
) {
    let count = credits["availableCount"].as_u64().unwrap_or_default();
    if count == 0 {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(if count == 1 {
            tr("1 reset credit", "초기화 크레딧 1개").to_owned()
        } else {
            message!("{count} reset credits", "초기화 크레딧 {count}개")
        });
        if credits["nextExpiresAt"].is_string() {
            caption(
                ui,
                &message!("Expires {}", "{} 만료", date(&credits["nextExpiresAt"])),
            );
        }
    });
    if !allow {
        return;
    }
    let mut choices = rows(credits, "options").to_owned();
    if choices.is_empty() {
        choices.push(
            json!({"creditId":credits["nextCreditId"],"label":tr("Reset limits", "한도 초기화")}),
        );
    }
    ui.horizontal_wrapped(|ui| {
        for choice in choices {
            let mut request = base.clone();
            if choice["creditId"].is_string() {
                request["creditId"] = choice["creditId"].clone();
            }
            if *confirm == request {
                ui.colored_label(
                    error_color(),
                    tr("This uses one reset credit.", "크레딧 1개를 사용합니다."),
                );
                if ui.button(tr("Use credit", "사용 확인")).clicked() {
                    *confirm = Value::Null;
                    *action = Some(Change::Consume(request));
                }
                if ui.button(tr("Cancel", "취소")).clicked() {
                    *confirm = Value::Null;
                }
            } else if ui.button(s(&choice, "label")).clicked() {
                *confirm = request;
            }
        }
    });
}

impl App {
    pub(crate) fn open_limits(&mut self) {
        self.open_settings(6);
        self.settings.accounts.limits = true;
    }
    pub(crate) fn refresh_accounts(&mut self) {
        self.load(
            Job::CheckProviders,
            "server.refreshProviders",
            json!({"fresh":true,"refreshModels":true,"reloadSecrets":true,"omitProviders":true}),
        );
    }
    fn mode_owner(&self) -> Option<ModeOwner> {
        let target = self.command_target()?;
        let project = self.settings.ready_checkout(&target)?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock)
            || target.detail["thread"]["modelSelection"]["instanceId"] != self.provider
            || mode_driver(&self.config, &self.provider) != Some("claudeAgent")
        {
            return None;
        }
        Some(ModeOwner {
            environment: target.env.into(),
            generation: target.generation,
            project: target.project.into(),
            root: s(project, "workspaceRoot").into(),
            thread: target.thread.into(),
            cwd: self.cwd(),
            instance: self.provider.clone(),
            clock,
        })
    }

    pub(crate) fn permission_limits_ready(&self) -> bool {
        match mode_driver(&self.config, &self.provider) {
            Some("claudeAgent") => {
                // The thread projection may arrive before the sidebar. A
                // contradictory shell cannot authorize a mode change.
                !self.jobs.busy(Job::ModeLimits)
                    && self.command_target().is_some_and(|t| {
                        t.row
                            .get("modelSelection")
                            .is_none_or(|m| m["instanceId"] == self.provider)
                    })
                    && self
                        .settings
                        .accounts
                        .limits_ready(self.mode_owner().as_ref())
            }
            Some(_) => true,
            None => false,
        }
    }

    pub(crate) fn check_modes(&mut self) {
        self.settings.accounts.modes = None;
        if rows(&self.config, "providers").iter().any(|p| {
            p["instanceId"] == self.provider && p["driver"] == "claudeAgent" && p["enabled"] == true
        }) {
            let owner = self.mode_owner();
            self.load(
                Job::ModeLimits,
                "server.getProviderRuntimeModeLimits",
                json!({"instanceId":self.provider,"cwd":self.cwd()}),
            );
            let serial = self.jobs.last_issued();
            self.settings.accounts.modes = owner.map(|owner| ModeRead {
                owner,
                serial,
                reply: None,
            });
        }
    }

    pub(crate) fn account_error(&mut self, job: Job, error: String) {
        let state = &mut self.settings.accounts;
        match job {
            Job::ModeLimits => state.modes = None,
            Job::CodexFeedback => {
                state.result = Some(Notice::Error(error));
                state.send = false;
            }
            _ => state.error = error,
        }
    }

    pub(crate) fn receive_account(&mut self, job: Job, serial: u64, data: Value) {
        if job == Job::ModeLimits {
            let owner = self.mode_owner();
            self.settings
                .accounts
                .receive_limits(serial, owner.as_ref(), data);
            return;
        }
        let state = &mut self.settings.accounts;
        match job {
            Job::CodexFeedback => {
                state.report = None;
                state.result = Some(Notice::Sent(s(&data, "feedbackId").to_owned()));
                state.send = false;
                return;
            }
            Job::UsageSettings => {
                state.edit = None;
                self.config["settings"] = data;
                state.notice = Some(Notice::Saved);
            }
            Job::UseReset => {
                let (english, korean) = match s(&data, "outcome") {
                    "reset" => ("Usage limits reset.", "사용 한도를 초기화했습니다."),
                    "alreadyRedeemed" => (
                        "That credit was already redeemed.",
                        "이미 사용한 크레딧입니다.",
                    ),
                    "nothingToReset" => {
                        ("Nothing to reset right now.", "초기화할 한도가 없습니다.")
                    }
                    _ => ("No reset credits left.", "남은 크레딧이 없습니다."),
                };
                state.notice = Some(Notice::Reset {
                    english,
                    korean,
                    warning: s(&data, "warning").to_owned(),
                });
                self.refresh_accounts();
            }
            _ => {}
        }
        self.load(Job::Config, "server.getConfig", json!({}));
    }
    #[cfg(feature = "smoke")]
    pub(crate) fn test_limit_form(&mut self) {
        self.settings.accounts.edit = Some(Source::open("", &Value::Null));
    }

    pub(super) fn account_screen(&mut self, ui: &mut Ui) -> bool {
        let busy = [Job::CheckProviders, Job::UseReset, Job::UsageSettings]
            .iter()
            .any(|j| self.jobs.busy(*j));
        let state = &mut self.settings.accounts;
        let policy = Policy::from_config(&self.config);
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(!state.limits, tr("Usage by thread", "대화별 소비량"))
                .clicked()
            {
                state.leave();
            }
            if ui
                .selectable_label(state.limits, tr("Account limits", "계정 한도"))
                .clicked()
            {
                state.limits = true;
            }
            if state.limits {
                if state.edit.is_some() {
                    if button(ui, Icon::Back, tr("Back", "목록"), false).clicked() {
                        state.edit = None;
                    }
                } else if busy {
                    ui.spinner();
                } else {
                    if button(ui, Icon::Refresh, tr("Refresh", "새로고침"), false).clicked() {
                        action = Some(Change::Refresh);
                    }
                    let locked = policy.pinned("usageLimitSources");
                    if locked {
                        caption(ui, &policy.reason());
                    }
                    if ui
                        .add_enabled_ui(!locked, |ui| {
                            button(ui, Icon::Plus, tr("Add source", "서버 추가"), false)
                        })
                        .inner
                        .clicked()
                    {
                        state.edit = Some(Source::open("", &Value::Null));
                    }
                }
            }
        });
        if !state.limits {
            return false;
        }
        if let Some(notice) = &state.notice {
            notice.show(ui);
        }
        if !state.error.is_empty() {
            ui.colored_label(error_color(), &state.error);
        }
        ui.add_space(8.);
        ui.add_enabled_ui(!busy,|ui|{
            if let Some(source)=&mut state.edit{
                if let Some(v)=source.draw(ui){action=Some(Change::Save(v));}
                return;
            }
            heading(ui,tr("Provider usage limits", "제공자 사용 한도"));
            caption(ui,tr("Refresh checks installed providers and connected usage sources.", "새로고침하면 설치된 제공자와 연결한 사용량 서버에서 정보를 읽습니다."));
            for p in rows(&self.config,"providers"){
                if p["installed"]!=true||p["enabled"]==false||!matches!(s(p,"driver"),"codex"|"claudeAgent"){continue;}
                let instance=s(p,"instanceId");
                let limits=&p["usageLimits"];
                ui.push_id(instance,|ui|card(ui,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        ui.strong(s(p,"displayName"));
                        if let Some(email)=p["auth"]["email"].as_str(){caption(ui,email);}
                        if limits["checkedAt"].is_string()&&limits["needsUsageAccess"]!=true{caption(ui,&date(&limits["checkedAt"]));}
                    });
                    if p["driver"]=="claudeAgent"{
                        let mut profile=self.config["settings"]["providerInstances"][instance].clone();
                        let mut allow=profile["usageAccess"]=="allowed";
                        if managed_checkbox(ui,&self.config,&format!("providerInstances.{instance}"), &mut allow,tr("Allow usage checks for this account", "이 계정에서 사용량 조회 허용")){
                            if !profile.is_object(){profile=json!({"driver":p["driver"]});}
                            profile["usageAccess"]=json!(if allow{"allowed"}else{"denied"});
                            action=Some(Change::Save(json!({"patch":{},"providerInstanceMutation":{
                                "instanceId":instance,"operation":"upsert","instance":profile
                            }})));
                        }
                        if !allow{return;}
                    }
                    meter(ui,limits);
                    reset_options(ui,&limits["resetCredits"],json!({"instanceId":instance}),
                        !cfg!(target_os="macos")||p["driver"]!="claudeAgent",&mut state.confirm,&mut action);
                }));
            }
            heading(ui,tr("Connected usage sources", "연결한 사용량 서버"));
            let mut any=false;
            for (name,cfg) in self.config["settings"]["usageLimitSources"].as_object().into_iter().flat_map(|v|v.iter()){
                any=true;
                ui.push_id(name,|ui|card(ui,|ui|{
                    let snapshot=rows(&self.config,"usageLimitSources").iter().find(|item|item["id"]==*name).unwrap_or(&Value::Null);
                    ui.horizontal_wrapped(|ui|{
                        ui.strong(cfg["label"].as_str().unwrap_or(name));
                        chip(ui,s(cfg,"kind"),muted());
                        caption(ui,s(cfg,"url"));
                        let locked=lock_note(ui,policy.setting(&format!("usageLimitSources.{name}")));
                        if ui.add_enabled(!locked,egui::Button::new(tr("Edit", "편집"))).clicked(){action=Some(Change::Edit(name.into(),cfg.clone()));}
                    });
                    if cfg["enabled"]==false{caption(ui,tr("Disabled", "사용 안 함"));return;}
                    if snapshot.is_null(){caption(ui,tr("Refresh to check limits", "새로고침하여 한도 확인"));return;}
                    if let Some(error)=snapshot["error"].as_str(){ui.colored_label(error_color(),error);}
                    for account in rows(snapshot,"quotaAccounts"){
                        ui.label(s(account,"label"));meter(ui,account);
                    }
                    for account in rows(snapshot,"accounts"){
                        ui.push_id(s(account,"id"),|ui|{
                            ui.separator();
                            ui.label(account["email"].as_str().unwrap_or_else(||s(account,"id")));
                            meter(ui,&account["usageLimits"]);
                            if account["driver"]=="codex"{
                                reset_options(ui,&account["usageLimits"]["resetCredits"],json!({"sourceId":name,"accountId":account["id"]}),
                                    true,&mut state.confirm,&mut action);
                            }
                        });
                    }
                }));
            }
            if !any{caption(ui,tr("Add an HTTP or CLIProxy source to see limits for multiple accounts together.", "HTTP 또는 CLIProxy 서버를 추가하면 여러 계정의 한도를 함께 볼 수 있습니다."));}
        });
        if let Some(change) = action {
            state.error.clear();
            state.notice = None;
            state.confirm = Value::Null;
            match change {
                Change::Refresh => self.refresh_accounts(),
                Change::Save(payload) => {
                    self.load(Job::UsageSettings, "server.updateSettings", payload)
                }
                Change::Edit(id, cfg) => state.edit = Some(Source::open(&id, &cfg)),
                Change::Consume(payload) => {
                    self.load(Job::UseReset, "provider.consumeResetCredit", payload)
                }
            }
        }
        true
    }

    pub(super) fn feedback_form(&mut self, ui: &mut Ui) {
        let latest = rows(&self.detail, "runs")
            .iter()
            .rev()
            .find(|v| v["providerThreadId"].is_string());
        let Some(run) = latest else {
            return;
        };
        if !rows(&self.config, "providers")
            .iter()
            .any(|p| p["driver"] == "codex" && p["instanceId"] == run["providerInstanceId"])
        {
            return;
        }
        let state = &mut self.settings.accounts;
        let mut upload = None;
        egui::CollapsingHeader::new(tr("Report a Codex issue", "Codex 문제 보고"))
            .id_salt("Codex 문제 보고")
            .show(ui, |ui| {
                if let Some(result) = &state.result {
                    result.show(ui);
                }
                if self.jobs.busy(Job::CodexFeedback) {
                    ui.spinner();
                    return;
                }
                ui.label(message!(
                    "Current thread · {}",
                    "현재 대화 · {}",
                    s(&self.detail["thread"], "title")
                ));
                caption(
                    ui,
                    tr(
                        "This sends the selected Codex thread ID, diagnostic logs and your description to OpenAI. Logs may include conversation content and project information.",
                        "선택한 Codex 대화의 식별자와 진단 로그, 입력한 설명을 OpenAI에 전송합니다. 로그에는 대화 내용과 프로젝트 정보가 포함될 수 있습니다.",
                    ),
                );
                let message = state.report.get_or_insert_default();
                if ui
                    .add(
                        egui::TextEdit::multiline(message)
                            .hint_text(tr("What went wrong?", "어떤 문제가 있었나요?"))
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    state.send = false;
                }
                if ui
                    .button(if state.send {
                        tr("Confirm and send logs", "로그 포함 전송 확인")
                    } else {
                        tr("Review report", "전송 검토")
                    })
                    .clicked()
                {
                    if state.send {
                        let mut data = json!({"threadId":self.thread});
                        if !message.trim().is_empty() {
                            data["reason"] = json!(message.trim());
                        }
                        upload = Some(data);
                        state.send = false;
                    } else {
                        state.send = true;
                    }
                }
                if state.send && ui.button(tr("Cancel", "취소")).clicked() {
                    state.send = false;
                }
            });
        if let Some(data) = upload {
            self.load(Job::CodexFeedback, "provider.uploadFeedback", data);
        }
    }
}
