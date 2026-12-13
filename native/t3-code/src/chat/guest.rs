use super::*;
use crate::settings::forms::{card, date};
use egui::{Align2, Context};
use zeroize::Zeroize;

#[derive(Default)]
pub struct Guest {
    open: bool,
    id: String,
    invite: String,
    confirm: Option<&'static str>,
    error: String,
    copied: bool,
}
impl Guest {
    pub(crate) fn dialog_open(&self) -> bool {
        self.open
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.invite.zeroize();
    }
}
enum Action {
    Connect,
    Create,
    Stop,
    Send(String),
    Dismiss(String),
    Save(Value),
}
fn count(share: &Value) -> usize {
    rows(share, "messages")
        .iter()
        .filter(|m| m["status"] == "pending")
        .count()
}

impl Guest {
    fn show(&mut self, ui: &mut Ui, share: &Value, enabled: bool, running: bool) -> Option<Action> {
        let mut action = None;
        let n = count(share);
        let expired = chrono::DateTime::parse_from_rfc3339(s(share, "expiresAt"))
            .is_ok_and(|v| v <= chrono::Utc::now());
        if share.is_object() {
            ui.horizontal_wrapped(|ui| {
                if expired {
                    chip(ui, "초대 만료", muted());
                } else if !enabled {
                    chip(ui, "비활성", muted());
                } else if share["guestName"].is_string() {
                    chip(ui, "참여함", success());
                } else {
                    chip(ui, "초대 중", accent());
                }
                ui.strong(share["guestName"].as_str().unwrap_or("게스트 한 명"));
                caption(ui, &format!("{} 만료", date(&share["expiresAt"])));
            });
            if enabled && !expired && share["guestName"].is_null() {
                if self.id == share["id"] && !self.invite.is_empty() {
                    card(ui, |ui| {
                        ui.label("이 링크를 받은 사람 중 처음 한 명만 참여할 수 있습니다.");
                        ui.horizontal_wrapped(|ui| {
                            if button(
                                ui,
                                Icon::Clone,
                                if self.copied {
                                    "복사됨"
                                } else {
                                    "초대 링크 복사"
                                },
                                false,
                            )
                            .clicked()
                            {
                                ui.ctx().copy_text(self.invite.clone());
                                self.copied = true;
                            }
                            caption(ui, s(share, "host"));
                        });
                        caption(ui, "링크는 이 창에서만 복사할 수 있습니다.");
                    });
                } else {
                    caption(
                        ui,
                        "초대 주소가 필요하면 링크를 교체하세요. 이전 주소는 취소됩니다.",
                    );
                }
            }
        }
        if n > 0 {
            ui.add_space(8.);
            ui.strong(format!("검토할 제안 {n}개"));
            caption(
                ui,
                "내용과 첨부를 확인하세요. 전송하면 현재 모델과 권한으로 작업을 실행합니다.",
            );
        }
        for msg in rows(share, "messages")
            .iter()
            .filter(|v| v["status"] == "pending")
        {
            let key = s(msg, "id");
            ui.push_id(key, |ui| {
                card(ui, |ui| {
                    caption(ui, &date(&msg["submittedAt"]));
                    if !s(msg, "text").is_empty() {
                        ui.label(s(msg, "text"));
                    }
                    for file in rows(msg, "attachments") {
                        let size = file["sizeBytes"]
                            .as_u64()
                            .unwrap_or_default()
                            .div_ceil(1024);
                        if ui
                            .link(format!("{}   ·   {size} KB", s(file, "name")))
                            .on_hover_text("다른 이름으로 저장")
                            .clicked()
                        {
                            action = Some(Action::Save(file.clone()));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .allocate_ui(vec2(154., 35.), |ui| {
                                primary(
                                    ui,
                                    Icon::Send,
                                    if running {
                                        "대기열에 추가"
                                    } else {
                                        "승인하고 전송"
                                    },
                                )
                            })
                            .inner
                            .clicked()
                        {
                            action = Some(Action::Send(key.into()));
                        }
                        if ui.button("거절").clicked() {
                            action = Some(Action::Dismiss(key.into()));
                        }
                    });
                })
            });
        }
        let answered = rows(share, "messages")
            .iter()
            .rev()
            .filter(|v| v["status"] != "pending")
            .collect::<Vec<_>>();
        if !answered.is_empty() {
            ui.collapsing(format!("처리한 제안 {}", answered.len()), |ui| {
                for message in answered {
                    ui.horizontal(|ui| {
                        if message["status"] == "sent" {
                            chip(ui, "보냄", success());
                        } else {
                            chip(ui, "거절", muted());
                        }
                        ui.add(egui::Label::new(s(message, "text")).truncate());
                    });
                }
            });
        }
        ui.add_space(8.);
        ui.separator();
        if !enabled {
            ui.label("T3 Connect 설정에서 게스트 초대를 켜세요.");
            if button(ui, Icon::Settings, "연결 설정", false).clicked() {
                action = Some(Action::Connect);
            }
        }
        if let Some(next) = self.confirm {
            if next == "close" {
                ui.colored_label(
                    error_color(),
                    "공유를 종료하면 모든 접속이 끊기고 대기 중인 제안과 첨부가 삭제됩니다.",
                );
            } else {
                ui.label("게스트가 이 대화의 이전 메시지와 새 메시지, 도구 실행 내역, 첨부 파일을 볼 수 있습니다.");
                caption(
                    ui,
                    "초대는 24시간 유효합니다. 기존 링크와 세션은 즉시 취소됩니다.",
                );
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if next == "close" {
                        "공유 종료 확인"
                    } else {
                        "초대 링크 만들기"
                    })
                    .clicked()
                {
                    action = Some(if next == "close" {
                        Action::Stop
                    } else {
                        Action::Create
                    });
                    self.confirm = None;
                }
                if ui.button("취소").clicked() {
                    self.confirm = None;
                }
            });
        } else {
            if enabled && !share.is_object() {
                ui.label("한 명을 초대해 대화를 함께 보고 메시지 제안을 받을 수 있습니다.");
                caption(ui, "실행 중인 T3 Connect 터널이 필요합니다.");
            }
            ui.horizontal_wrapped(|ui| {
                if enabled
                    && n == 0
                    && ui
                        .button(if share.is_object() {
                            "링크 교체"
                        } else {
                            "게스트 초대"
                        })
                        .clicked()
                {
                    self.confirm = Some("open");
                }
                if share.is_object() && ui.button("공유 종료").clicked() {
                    self.confirm = Some("close");
                }
                if enabled && ui.button("연결 설정").clicked() {
                    action = Some(Action::Connect);
                }
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(error_color(), &self.error);
        }
        action
    }
}
impl App {
    pub(crate) fn guest_menu(&mut self, ui: &mut Ui) {
        let t = &self.detail["thread"];
        if t["id"].is_string()
            && t["archivedAt"].is_null()
            && ui
                .button(if t["guestShare"].is_object() {
                    "게스트 공유 관리"
                } else {
                    "게스트 초대…"
                })
                .clicked()
        {
            self.guest.open = true;
            ui.close();
        }
    }
    pub(super) fn guest_badge(&mut self, ui: &mut Ui) {
        let share = &self.detail["thread"]["guestShare"];
        if !share.is_object() {
            return;
        }
        let n = count(share);
        let label = if n == 0 {
            "공유 관리".to_string()
        } else {
            format!("게스트 제안 {n}")
        };
        if button(ui, Icon::Globe, &label, n > 0).clicked() {
            self.guest.open = true;
        }
    }
    pub(crate) fn received_invite(&mut self, data: &Value) {
        if self.guest.open {
            self.guest.id = s(&data["share"], "id").into();
            self.guest.invite.zeroize();
            self.guest.invite = s(data, "url").into();
            self.guest.copied = false;
            self.detail["thread"]["guestShare"] = data["share"].clone();
        }
        self.pending_sync = true;
    }
    pub(crate) fn guest_failed(&mut self, error: &str) {
        self.guest.error = match error {
            "disabled" => "게스트 초대가 꺼져 있습니다.",
            "connect_unavailable" => "T3 Connect 터널이 실행 중인지 확인하세요.",
            "thread_unavailable" => "보관 중인 대화이거나 처리하지 않은 게스트 제안이 있습니다.",
            _ => "초대 링크를 만들지 못했습니다. 연결 상태를 확인하고 다시 시도하세요.",
        }
        .into();
    }
    pub(super) fn export_attachment(&mut self, file: &Value) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("첨부 파일 저장")
            .set_file_name(s(file, "name"))
            .save_file()
        {
            self.load(
                Job::ExportAttachment,
                "desktop.exportAttachment",
                json!({"attachmentId":file["id"],"path":path}),
            );
        }
    }
    pub(crate) fn guest_dialog(&mut self, ctx: &Context) {
        if !self.guest.open || self.settings.visible {
            return;
        }
        let share = &self.detail["thread"]["guestShare"];
        let running = rows(&self.detail, "runs")
            .iter()
            .any(|r| r["completedAt"].is_null());
        let enabled = self.config["settings"]["guestSharingEnabled"] == true;
        let busy = self.jobs.busy(Job::Guest) || self.jobs.busy(Job::Mutate);
        let mut keep = true;
        let mut action = None;
        egui::Window::new("게스트 공유")
            .open(&mut keep)
            .anchor(Align2::CENTER_CENTER, vec2(0., 0.))
            .collapsible(false)
            .resizable(false)
            .default_width(486.)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 60.).clamp(245., 486.));
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 126.).max(120.))
                        .show(ui, |ui| {
                            action = self.guest.show(ui, share, enabled, running);
                        });
                });
                if busy {
                    ui.spinner();
                }
            });
        match action {
            Some(Action::Connect) => {
                keep = false;
                self.open_settings(10);
                self.show_connect();
            }
            Some(Action::Create) => {
                self.guest.error.clear();
                self.load(
                    Job::Guest,
                    "guestShare.create",
                    json!({"threadId":self.thread}),
                );
            }
            Some(Action::Stop) => {
                keep = false;
                self.command(Job::Mutate, json!({"type":"thread.guest-share.close"}));
            }
            Some(Action::Send(key)) => {
                self.command(Job::Mutate,json!({"type":"message.dispatch","createdBy":"user","creationSource":"web",
                    "messageId":id(),"guestMessageId":key,"text":"","attachments":[],"modelSelection":self.selection(),
                    "dispatchMode":{"type":if running{"queue_after_active"}else{"start_immediately"}}}));
            }
            Some(Action::Dismiss(key)) => self.command(
                Job::Mutate,
                json!({"type":"thread.guest-message.dismiss","guestMessageId":key}),
            ),
            Some(Action::Save(file)) => self.export_attachment(&file),
            None => {}
        }
        if !keep {
            self.guest = Default::default();
        }
    }
}
#[cfg(feature = "smoke")]
impl App {
    pub(crate) fn test_guest(&mut self) {
        self.settings.visible = false;
        self.config["settings"]["guestSharingEnabled"] = json!(true);
        self.guest.open = true;
        let share = json!({"id":"test-guest","guestName":"서연","expiresAt":(chrono::Utc::now()+chrono::Duration::hours(12)).to_rfc3339(),
            "messages":[{"text":"목록에서 마지막으로 선택한 저장소를 기억하도록 바꿔 주세요.","submittedAt":chrono::Utc::now().to_rfc3339(),
                "id":"fixture","status":"pending","attachments":[{"name":"sample.txt","sizeBytes":1024}]}]});
        self.detail["thread"]["guestShare"] = share;
    }
}
