use super::*;
use crate::app::Draft;
use serde::Deserialize;

pub struct Rewind {
    origin: Value,
    message: Draft,
    dropped: usize,
    restore: bool,
    files: bool,
}

pub fn stored_drafts<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Draft>, D::Error> {
    let entries = Vec::<Value>::deserialize(de)?;
    Ok(entries
        .into_iter()
        .filter_map(|v| {
            if let Value::String(text) = v {
                Some(Draft {
                    text,
                    attachments: vec![],
                })
            } else {
                serde_json::from_value(v).ok()
            }
        })
        .take(100)
        .collect())
}

impl App {
    pub fn stash(&mut self) {
        if self.jobs.busy(Job::Attachment) || self.sending.is_some() {
            return;
        }
        let stash = &mut self.settings.prefs.stash;
        if self.draft != Draft::default() {
            if stash.len() >= 100 {
                self.error = Some("보관한 메시지가 100개입니다. 일부를 먼저 복원해 주세요.".into());
                return;
            }
            stash.push(std::mem::take(&mut self.draft));
        } else if stash.len() == 1 {
            self.draft = stash.pop().unwrap();
        } else if !stash.is_empty() {
            self.stash_open = true;
        }
        self.focus = true;
    }

    pub(crate) fn begin_rewind(&mut self, item: &Value) {
        if self.tools.dirty() {
            self.error = Some("편집 중인 파일을 먼저 저장해 주세요.".into());
            return;
        }
        if self.sending.is_some() || self.jobs.busy(Job::Attachment) {
            return;
        }
        let Some(run) = rows(&self.detail, "runs")
            .iter()
            .find(|r| r["id"] == item["runId"])
        else {
            return;
        };
        let Some(ordinal) = run["ordinal"].as_u64() else {
            return;
        };
        let checkpoints = rows(&self.detail, "checkpoints");
        let Some(cp) = checkpoints.iter().rev().find(|cp| {
            s(cp, "scopeId").starts_with("root:")
                && cp["ordinalWithinScope"]
                    .as_u64()
                    .is_some_and(|n| n < ordinal)
        }) else {
            self.error = Some("이 위치에서 사용할 수 있는 체크포인트가 없습니다.".into());
            return;
        };
        let lower = cp["ordinalWithinScope"].as_u64().unwrap_or_default();
        let count = rows(&self.detail, "runs")
            .iter()
            .filter(|r| r["ordinal"].as_u64().is_some_and(|v| v > lower))
            .count();
        let can_restore = self.detail["thread"]["worktreePath"].is_string()
            && checkpoints.iter().any(|entry| {
                entry["ordinalWithinScope"] == lower
                    && entry["status"] == "ready"
                    && entry["conversationOnly"] != true
            });
        self.rewind = Some(Rewind {
            origin: cp.clone(),
            message: Draft {
                text: s(item, "text").into(),
                attachments: rows(item, "attachments").to_vec(),
            },
            dropped: count,
            restore: false,
            files: can_restore,
        });
    }

    pub fn did_rewind(&mut self) {
        if let Some(rollback) = self.rewind.take() {
            if self.draft != Draft::default() {
                self.settings
                    .prefs
                    .stash
                    .push(std::mem::take(&mut self.draft));
            }
            self.draft = rollback.message;
            self.focus = true;
            self.pending_sync = true;
            self.queue = Default::default();
            if rollback.restore {
                self.git_refresh();
                if matches!(self.tools.panel, Panel::Files | Panel::Diff) {
                    self.load_panel();
                }
            }
        }
    }

    pub fn history_windows(&mut self, ctx: &egui::Context) {
        if self.stash_open {
            let mut visible = true;
            let mut choice = None;
            egui::Window::new("보관한 메시지")
                .collapsible(false)
                .open(&mut visible)
                .resizable(true)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(340.)
                        .show(ui, |ui| {
                            for (index, draft) in self.settings.prefs.stash.iter().enumerate().rev()
                            {
                                ui.push_id(index, |ui| {
                                    ui.horizontal(|ui| {
                                        let label = if draft.text.trim().is_empty() {
                                            "첨부 파일"
                                        } else {
                                            &draft.text
                                        };
                                        ui.add_sized(
                                            [325., 27.],
                                            egui::Label::new(label).truncate(),
                                        )
                                        .on_hover_text(&draft.text);
                                        caption(ui, &format!("첨부 {}", draft.attachments.len()));
                                        if ui.button("복원").clicked() {
                                            choice = Some(index);
                                        }
                                    });
                                });
                            }
                        });
                });
            if let Some(index) = choice {
                let draft = self.settings.prefs.stash.remove(index);
                if self.draft != Draft::default() {
                    self.settings
                        .prefs
                        .stash
                        .push(std::mem::take(&mut self.draft));
                }
                self.draft = draft;
                self.focus = true;
                visible = false;
            }
            self.stash_open = visible;
        }
        let Some(rewind) = &mut self.rewind else {
            return;
        };
        let busy = self.jobs.busy(Job::Rewind);
        let mut cancel = false;
        let mut apply = None;
        egui::Modal::new(egui::Id::new("rewind")).show(ctx,|ui|{
            ui.set_width(425.);
            ui.heading("여기서 다시 작성");
            ui.add_space(4.);
            ui.label(format!("이 메시지를 포함해 이후 작업 {}개를 대화에서 제거하고 메시지를 입력창으로 가져옵니다.",rewind.dropped));
            ui.label("다음 요청은 남은 대화 내용으로 새 세션에서 시작합니다. 외부 서비스에 적용된 작업은 유지됩니다.");
            if self.draft!=Draft::default(){caption(ui,"현재 작성 중인 메시지는 보관함으로 이동합니다.");}
            ui.separator();
            ui.radio_value(&mut rewind.restore,false,"대화만 되돌리고 파일 변경 유지");
            ui.add_enabled_ui(rewind.files,|ui|{
                ui.radio_value(&mut rewind.restore,true,"워크트리의 파일도 체크포인트로 복원");
            });
            if rewind.restore{ui.colored_label(error_color(),"체크포인트 이후 직접 수정하거나 추가한 파일도 복원 대상입니다. 스테이징 영역은 유지됩니다.");}
            else if !rewind.files{caption(ui,"파일 복원에는 별도 Git 워크트리와 파일 체크포인트가 필요합니다.");}
            if let Some(message)=&self.error{ui.colored_label(error_color(),message);}
            if busy{ui.spinner();return;}
            ui.horizontal(|ui|{
                if ui.button("취소").clicked(){cancel=true;}
                if ui.button("되돌리고 수정").clicked(){
                    if self.draft!=Draft::default()&&self.settings.prefs.stash.len()>=100{
                        self.error=Some("메시지 보관함을 비운 뒤 다시 시도하세요.".into());
                    }else{
                        apply=Some(json!({"type":"checkpoint.rollback","scopeId":rewind.origin["scopeId"],
                            "checkpointId":rewind.origin["id"],"restoreFiles":rewind.restore}));
                    }
                }
            });
        });
        if cancel {
            self.rewind = None;
        }
        if let Some(input) = apply {
            self.error = None;
            self.command(Job::Rewind, input);
        }
    }
}
