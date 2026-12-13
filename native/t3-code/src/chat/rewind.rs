use super::*;
use crate::locale::{message, tr};
use crate::{
    app::Draft,
    prompt_stash::{self, MAX_ENTRIES, Plan},
};
use serde::Deserialize;

mod stash_badge;
mod stash_row;
use stash_row::Action;

fn stash_error(error: &'static str) -> &'static str {
    // Only errors from the in-process stash helper. Never translate user text or server errors.
    match error {
        prompt_stash::FULL => tr(
            "The stash already holds 100 prompts. Restore or delete one first.",
            error,
        ),
        "메시지는 최대 1 MiB, 첨부는 최대 32개까지 보관할 수 있습니다." => {
            tr(
                "Each stashed prompt can contain up to 1 MiB of text and 32 attachments.",
                error,
            )
        }
        "메시지가 너무 길거나 첨부가 32개를 넘습니다. 초안을 비운 뒤 복원하세요." => {
            tr(
                "The combined prompt is too long or has more than 32 attachments. Clear your draft before restoring it.",
                error,
            )
        }
        _ => error,
    }
}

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
        .take(MAX_ENTRIES)
        .collect())
}

impl App {
    fn stash_ready(&self) -> bool {
        !self.jobs.busy(Job::Attachment)
            && self.sending.is_none()
            && !self.voice.busy()
            && self.rewind.is_none()
            && !self.detail["thread"]["archivedAt"].is_string()
            && !rows(&self.detail, "runtimeRequests")
                .iter()
                .any(|r| r["status"] == "pending")
    }

    pub fn stash(&mut self) {
        if !self.stash_ready() {
            return;
        }
        let stash = &mut self.settings.prefs.stash;
        match prompt_stash::plan(&self.draft.text, self.draft.attachments.len(), stash.len()) {
            Ok(Plan::Save(prompt)) => {
                self.draft.text.truncate(prompt.len());
                stash.push(std::mem::take(&mut self.draft));
                self.stash_open = false;
            }
            Ok(Plan::RestoreOne) => {
                self.draft = stash.pop().unwrap();
                self.stash_open = false;
            }
            Ok(Plan::Toggle) => self.stash_open = !self.stash_open,
            Err(message) => {
                self.error = Some(stash_error(message).into());
                return;
            }
        }
        self.commands.recall = Default::default();
        self.focus = true;
    }

    pub(crate) fn begin_rewind(&mut self, item: &Value) {
        if self.tools.dirty() {
            self.error = Some(
                tr(
                    "Save your file edits first.",
                    "편집 중인 파일을 먼저 저장해 주세요.",
                )
                .into(),
            );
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
            self.error = Some(
                tr(
                    "No checkpoint is available here.",
                    "이 위치에서 사용할 수 있는 체크포인트가 없습니다.",
                )
                .into(),
            );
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
        let allow_action = self.prepare_stash_drawer(ctx);
        if self.stash_open {
            let mut visible = true;
            let mut choice = None;
            let mut delete = None;
            let ready = allow_action
                && self.stash_ready()
                && !self.awaiting_composer_reply()
                && !self.commands.ime_active();
            egui::Window::new(tr("Stashed prompts", "보관한 메시지"))
                .id(egui::Id::new("보관한 메시지"))
                .collapsible(false)
                .open(&mut visible)
                .resizable(true)
                .min_width(225.)
                .default_width(576.)
                .max_width((ctx.content_rect().width() - 36.).max(225.))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 120.).clamp(72., 340.))
                        .show(ui, |ui| {
                            if self.settings.prefs.stash.is_empty() {
                                caption(
                                    ui,
                                    tr("Nothing stashed yet.", "아직 보관한 메시지가 없습니다."),
                                );
                            }
                            for (index, draft) in self.settings.prefs.stash.iter().enumerate().rev()
                            {
                                match stash_row::show(ui, index, draft, ready) {
                                    Some(Action::Restore) => choice = Some(index),
                                    Some(Action::Delete) => delete = Some(index),
                                    None => (),
                                }
                            }
                        });
                });
            let stash = &mut self.settings.prefs.stash;
            if let Some(index) = choice {
                let entry = &stash[index];
                match prompt_stash::merged(
                    &self.draft.text,
                    &self.draft.attachments,
                    &entry.text,
                    &entry.attachments,
                ) {
                    Ok((text, attachments)) => {
                        stash.remove(index);
                        self.draft = Draft { text, attachments };
                        self.commands.recall = Default::default();
                        self.focus = true;
                        visible = false;
                    }
                    Err(message) => self.error = Some(stash_error(message).into()),
                }
            } else if let Some(index) = delete {
                stash.remove(index);
                visible = !stash.is_empty();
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
            ui.set_width((ctx.content_rect().width() - 52.).clamp(230., 425.));
            ui.heading(tr("Edit from here", "여기서 다시 작성"));
            ui.add_space(4.);
            ui.label(message!("Remove all turns since this checkpoint ({}) and put this message back in the composer.", "이 메시지를 포함해 이후 작업 {}개를 대화에서 제거하고 메시지를 입력창으로 가져옵니다.",rewind.dropped));
            ui.label(tr("Your next message starts a new session with the remaining conversation. Actions already taken on external services won’t be undone.", "다음 요청은 남은 대화 내용으로 새 세션에서 시작합니다. 외부 서비스에 적용된 작업은 유지됩니다."));
            if self.draft!=Draft::default(){caption(ui,tr("Your current draft will move to the stash.", "현재 작성 중인 메시지는 보관함으로 이동합니다."));}
            ui.separator();
            ui.radio_value(&mut rewind.restore,false,tr("Revert and keep changes", "대화만 되돌리고 파일 변경 유지"));
            ui.add_enabled_ui(rewind.files,|ui|{
                ui.radio_value(&mut rewind.restore,true,tr("Revert files too", "워크트리의 파일도 체크포인트로 복원"));
            });
            if rewind.restore{ui.colored_label(error_color(),tr("Restoring the worktree also affects files you edited or added after the checkpoint. Staged changes stay in the index.", "체크포인트 이후 직접 수정하거나 추가한 파일도 복원 대상입니다. 스테이징 영역은 유지됩니다."));}
            else if !rewind.files{caption(ui,tr("To restore files, you need a separate Git worktree and a file checkpoint.", "파일 복원에는 별도 Git 워크트리와 파일 체크포인트가 필요합니다."));}
            if let Some(message)=&self.error{ui.colored_label(error_color(),message);}
            if busy{ui.spinner();return;}
            ui.horizontal(|ui|{
                if ui.button(tr("Cancel", "취소")).clicked(){cancel=true;}
                if ui.button(tr("Revert and edit", "되돌리고 수정")).clicked(){
                    if self.draft!=Draft::default()&&self.settings.prefs.stash.len()>=MAX_ENTRIES{
                        self.error=Some(tr("Free up space in the prompt stash and try again.", "메시지 보관함을 비운 뒤 다시 시도하세요.").into());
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
