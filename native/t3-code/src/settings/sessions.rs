use super::*;
use crate::locale::{message, tr};
use forms::{card, date};
#[derive(Default)]
pub(super) struct Sessions {
    visible: bool,
    list: Value,
    query: String,
    selected: Value,
    report: Value,
    // Jobs filters superseded serials and App checks the generation. Only
    // the current visit can use a surviving reply to change this view.
    pending_reply: Option<Job>,
}

impl Sessions {
    pub(super) fn leave_visit(&mut self) {
        self.pending_reply = None;
    }

    fn take_reply(&mut self, job: Job, project_page: bool) -> bool {
        self.pending_reply.take_if(|next| *next == job).is_some() && project_page && self.visible
    }

    pub(super) fn has_pending_selection(&self) -> bool {
        !self.selected.is_null()
    }

    pub(super) fn hide_idle_view(&mut self) {
        if !self.has_pending_selection() {
            self.leave_visit();
            self.visible = false;
        }
    }
}

impl App {
    pub fn receive_sessions(&mut self, job: Job, value: Value) {
        let project_page = self.settings.visible && self.settings.tab == 1;
        let view = &mut self.settings.sessions;
        let current = view.take_reply(job, project_page);
        match job {
            Job::Sessions if current => view.list = value,
            Job::ImportHistory => {
                if current {
                    view.selected = Value::Null;
                    view.report = value;
                    view.pending_reply = Some(Job::Sessions);
                    self.load(Job::Sessions, "agentSessions.scan", json!({}));
                }
                // Leaving a view does not undo a completed import.
                self.load(Job::Shell, "orchestration.subscribeShell", json!({}));
            }
            _ => {}
        }
    }
    pub fn show_session_import(&mut self) {
        self.open_settings(1);
        self.settings.sessions = Sessions {
            visible: true,
            pending_reply: Some(Job::Sessions),
            ..Default::default()
        };
        self.load(Job::Sessions, "agentSessions.scan", json!({}));
    }
    pub(super) fn session_import(&mut self, ui: &mut Ui) -> bool {
        if !self.settings.sessions.visible {
            if button(
                ui,
                Icon::Folder,
                tr(
                    "Import Codex, Claude Code and Pi threads",
                    "Codex · Claude · Pi 대화 가져오기",
                ),
                false,
            )
            .clicked()
            {
                self.show_session_import();
            }
            return false;
        }
        let view = &mut self.settings.sessions;
        let busy = self.jobs.busy(Job::Sessions) || self.jobs.busy(Job::ImportHistory);
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            if button(ui, Icon::Back, tr("Project", "프로젝트"), false).clicked() {
                view.leave_visit();
                view.visible = false;
            }
            ui.strong(tr(
                "Import projects and their threads",
                "프로젝트와 해당 스레드 가져오기",
            ));
            if busy {
                ui.spinner();
            } else if button(ui, Icon::Refresh, tr("Scan again", "다시 찾기"), false).clicked()
            {
                refresh = true;
            }
        });
        if refresh {
            self.show_session_import();
            return true;
        }
        caption(
            ui,
            tr(
                "These sessions were found on this computer. You can import up to 100 threads per project from the last 30 days. Your original history stays intact.",
                "이 컴퓨터에서 찾은 세션입니다. 최근 30일 안에 사용한 대화를 프로젝트당 최대 100개까지 가져옵니다. 원본 기록은 그대로 유지됩니다.",
            ),
        );
        ui.add_space(6.);
        if view.report.is_object() {
            let project = s(&view.report, "projectId");
            let mut open = None;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    chip(ui, tr("Import complete", "가져오기 완료"), success());
                    ui.label(message!(
                        "Imported: {}   Skipped: {}",
                        "추가·갱신 {}개   건너뜀 {}개",
                        view.report["importedCount"],
                        view.report["skippedCount"]
                    ));
                    if let Some(row) = rows(&self.shell, "threads")
                        .iter()
                        .find(|r| r["projectId"] == project && r["historyOrigin"] == "v1_import")
                        && button(
                            ui,
                            Icon::Chat,
                            tr("Open imported thread", "가져온 대화 열기"),
                            false,
                        )
                        .clicked()
                    {
                        open = Some((project.to_owned(), s(row, "id").to_owned()));
                    }
                });
                caption(ui, s(&view.report, "path"));
            });
            if let Some((project, thread)) = open {
                self.settings.visible = false;
                self.archived = false;
                self.switch(project, thread);
                return true;
            }
        }
        if view.list["truncated"] == true {
            ui.colored_label(
                error_color(),
                tr(
                    "Scan limit reached. Some projects or conversations may be missing.",
                    "검색 한도에 도달했습니다. 일부 프로젝트나 대화가 누락되었을 수 있습니다.",
                ),
            );
        }
        if view.selected.is_object() {
            let mut import = false;
            let mut cancel = false;
            card(ui, |ui| {
                ui.strong(s(&view.selected, "title"));
                ui.monospace(s(&view.selected, "path"));
                if !view.selected["projectId"].is_string() {
                    ui.label(tr("This opens the selected folder as a T3 Code project and imports its history.", "선택한 폴더를 T3 Code 프로젝트로 열고 기록을 가져옵니다."));
                }
                caption(
                    ui,
                    tr(
                        "Imported threads appear as completed. Send a new message to continue the original agent session.",
                        "가져온 대화는 완료된 상태로 표시됩니다. 새 메시지를 보내면 원래 에이전트 세션을 이어갑니다.",
                    ),
                );
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        import = primary(
                            ui,
                            Icon::Check,
                            tr("Import this project", "이 프로젝트 가져오기"),
                        )
                        .clicked();
                        cancel = ui.button(tr("Cancel", "취소")).clicked();
                    })
                });
            });
            if cancel {
                view.selected = Value::Null;
            }
            if import {
                view.pending_reply = Some(Job::ImportHistory);
                let input = view.selected.clone();
                self.load(Job::ImportHistory, "", input);
            }
            return true;
        }
        ui.add(
            egui::TextEdit::singleline(&mut view.query)
                .desired_width(f32::INFINITY)
                .hint_text(tr("Search by project path", "프로젝트 경로 검색")),
        );
        ui.add_space(6.);
        let mut count = 0;
        for entry in rows(&view.list, "candidates") {
            let path = s(entry, "path");
            if !path.to_lowercase().contains(&view.query.to_lowercase()) {
                continue;
            }
            count += 1;
            let mut pick = false;
            ui.push_id(path, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(s(entry, "title"));
                        for provider in rows(entry, "sources").iter().filter_map(Value::as_str) {
                            chip(
                                ui,
                                match provider {
                                    "claudeAgent" => "Claude",
                                    "codex" => "Codex",
                                    _ => "Pi",
                                },
                                muted(),
                            );
                        }
                        ui.small(message!(
                            "{} · {}",
                            "대화 {}개 · {}",
                            entry["threadCount"],
                            date(&entry["lastActiveAt"])
                        ));
                        let label = if entry["alreadyImported"] == true {
                            tr("Import more threads", "기록 추가")
                        } else {
                            tr("Add project", "프로젝트 추가")
                        };
                        if !busy && button(ui, Icon::Plus, label, false).clicked() {
                            pick = true;
                        }
                    });
                    caption(ui, path);
                })
            });
            if pick {
                view.selected = entry.clone();
                view.report = Value::Null;
            }
            if count == 100 {
                caption(
                    ui,
                    tr(
                        "Narrow the list by searching for part of a project path.",
                        "프로젝트 경로를 검색해 목록을 좁혀 주세요.",
                    ),
                );
                break;
            }
        }
        if count == 0 && !busy {
            ui.label(tr("No matching sessions.", "일치하는 세션이 없습니다."));
        }
        true
    }
}

#[cfg(test)]
mod project_entry_tests {
    use super::*;

    #[test]
    fn late_import_cannot_claim_the_next_visits_scan_or_selection() {
        let mut view = Sessions {
            visible: true,
            selected: json!({"path": "/sample"}),
            pending_reply: Some(Job::ImportHistory),
            ..Default::default()
        };
        view.leave_visit();
        assert!(!view.take_reply(Job::ImportHistory, true));
        assert_eq!(view.selected["path"], "/sample");
        view.pending_reply = Some(Job::Sessions);
        assert!(!view.take_reply(Job::ImportHistory, true));
        assert!(view.take_reply(Job::Sessions, true));
        assert!(!view.take_reply(Job::Sessions, true));

        view.pending_reply = Some(Job::ImportHistory);
        assert!(!view.take_reply(Job::ImportHistory, false));
        assert!(!view.take_reply(Job::ImportHistory, true));
        view.pending_reply = Some(Job::ImportHistory);
        assert!(view.take_reply(Job::ImportHistory, true));
    }

    #[test]
    fn pending_import_is_not_closed_and_idle_view_keeps_its_data() {
        let mut sessions = Sessions {
            visible: true,
            selected: json!({"path":"/sample"}),
            query: "sample".into(),
            ..Default::default()
        };
        sessions.hide_idle_view();
        assert!(sessions.visible && sessions.has_pending_selection());
        assert_eq!(sessions.selected["path"], "/sample");
        sessions.selected = Value::Null;
        sessions.hide_idle_view();
        assert!(!sessions.visible);
        assert_eq!(sessions.query, "sample");
    }
}
