use super::*;

#[derive(Default)]
pub struct Review {
    pub identity: Value,
    pub head: Value,
    pub activity: Value,
    pub files: Value,
    pub blob: Value,
    pub file: usize,
    pub viewed: Value,
    pub breakdown: Value,
    pub labels: Value,
    pub reviewers: Value,
    pub stack: Value,
    pub guide: Value,
    pub last_guide: Option<Instant>,
    pub inline: Value,
    pub drafts: Vec<Value>,
    pub report: Value,
    pub full: bool,
    pub side_by_side: bool,
    pub edit: Value,
    pub search: String,
}
impl Review {
    pub fn clear_composer(&mut self) {
        self.head = Value::Null;
        self.drafts.clear();
        self.inline = Value::Null;
        self.report = Value::Null;
    }
}

impl App {
    pub(super) fn verify_actor(&mut self) {
        let authenticated = s(&self.forge.review.identity, "viewer");
        let viewed = s(&self.forge.detail, "viewer");
        if !viewed.is_empty() && !viewed.eq_ignore_ascii_case(authenticated) {
            self.forge.loading_error = Banner::Local(
                "The account changed during this request. Refresh and try again.",
                "조회 중 계정이 바뀌었습니다. 새로고침하세요.",
            );
            self.forge.review.identity = Value::Null;
        }
    }
    pub(super) fn load_pr_tab(&mut self) {
        let args = self.forge.reference.clone();
        match self.forge.tab {
            0 => self.fetch(Task::Activity, "pullRequests.activity", args),
            1 => {
                self.fetch(Task::Files, "desktop.pullRequestFiles", args.clone());
                self.fetch(Task::Viewed, "pullRequests.filesViewed", args.clone());
                self.fetch(Task::Breakdown, "pullRequests.changeBreakdown", args);
            }
            2 => {}
            3 => {
                self.fetch(Task::Labels, "pullRequests.labelCandidates", args.clone());
                self.fetch(
                    Task::Reviewers,
                    "pullRequests.reviewerCandidates",
                    args.clone(),
                );
                self.fetch(Task::Stack, "pullRequests.stack", args);
            }
            4 => {
                self.forge.review.last_guide = Some(Instant::now());
                self.fetch(Task::ReadGuide, "pullRequests.reviewGuide", args);
            }
            _ => {}
        }
    }
    pub(super) fn receive_review(&mut self, task: Task, value: Value) {
        let r = &mut self.forge.review;
        match task {
            Task::Activity => r.activity = value,
            Task::Files => {
                r.files = value;
                r.file = r
                    .file
                    .min(r.files.as_array().map_or(0, |v| v.len().saturating_sub(1)));
                if r.full {
                    self.load_diff_blob();
                }
            }
            Task::Viewed => r.viewed = value,
            Task::Breakdown => r.breakdown = value,
            Task::Blob => r.blob = value,
            Task::Reviewers => r.reviewers = value,
            Task::Labels => r.labels = value,
            Task::Stack => r.stack = value,
            Task::Guide | Task::ReadGuide => r.guide = value,
            Task::ReviewReplies => {
                let id = r.report["loading"].clone();
                if let Some(thread) = r.activity["reviewThreads"]
                    .as_array_mut()
                    .and_then(|items| items.iter_mut().find(|t| t["id"] == id))
                {
                    if let Some(comments) = thread["comments"].as_array_mut() {
                        comments.extend_from_slice(rows(&value, "comments"));
                    }
                    thread["nextCommentsCursor"] = value["nextCursor"].clone();
                }
            }
            Task::Prepare => {
                if self.jobs.busy(Job::Create) {
                    return;
                }
                let mut link = fields(&self.forge.reference, &["host", "repository", "number"]);
                link["url"] = self.forge.detail["url"].clone();
                link["source"] = json!("manual");
                link["type"] = json!("thread.pull-request.link");
                let args = json!({"type":"existing_worktree","worktreePath":value["worktreePath"],"branch":value["branch"]});
                let title = format!("#{}  {}", link["number"], s(&self.forge.detail, "title"));
                self.create_in(s(&self.forge.reference, "projectId").into(), args, &title);
                if self.jobs.busy(Job::Create) {
                    self.forge.pending_link = Some(link);
                }
            }
            _ => {}
        }
    }
    pub(super) fn pull_view(&mut self, ui: &mut Ui) {
        let item = self.forge.detail.clone();
        ui.horizontal_wrapped(|ui| {
            badge(
                ui,
                if item["isDraft"] == true {
                    "draft"
                } else {
                    s(&item, "state")
                },
            );
            badge(ui, s(&item, "mergeability"));
            link(
                ui,
                &format!("{} #{}", s(&item, "repository"), item["number"]),
                s(&item, "url"),
            );
            if ui.small_button(tr("Copy link", "주소 복사")).clicked() {
                ui.ctx().copy_text(s(&item, "url").into());
            }
            if item["provider"] == "github"
                && ui
                    .add_enabled(
                        !self.fetching(Task::Prepare) && !self.tools.dirty(),
                        egui::Button::new(tr("Open in worktree", "워크트리에서 열기")),
                    )
                    .clicked()
            {
                self.fetch(
                    Task::Prepare,
                    "git.preparePullRequestThread",
                    json!({"cwd":item["workspaceRoot"],"mode":"worktree","reference":item["url"]}),
                );
            }
        });
        ui.add(egui::Label::new(RichText::new(s(&item, "title")).size(20.).strong()).truncate())
            .on_hover_text(s(&item, "title"));
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("@{}", s(&item["author"], "login")));
            ui.code(s(&item, "headBranch"));
            ui.weak("→");
            ui.code(s(&item, "baseBranch"));
            ui.colored_label(success(), format!("+{}", item["additions"]));
            ui.colored_label(error_color(), format!("−{}", item["deletions"]));
            for l in rows(&item, "labels").iter().take(5) {
                chip(ui, s(l, "name"), accent());
            }
        });
        self.thread_links(ui);
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            for (i, name) in [
                tr("Conversation", "대화"),
                tr("Files changed", "변경 파일"),
                tr("Checks", "CI 검사"),
                tr("Manage", "관리"),
                tr("Review guide", "리뷰 가이드"),
            ]
            .into_iter()
            .enumerate()
            {
                let label = match i {
                    1 => format!("{name}  {}", item["changedFiles"]),
                    2 => format!("{name}  {}", rows(&item, "checks").len()),
                    _ => name.into(),
                };
                if ui.selectable_value(&mut self.forge.tab, i, label).changed() {
                    self.forge.loading_error.clear();
                    self.load_pr_tab();
                }
            }
        });
        ui.separator();
        if self.forge.tab == 1 {
            self.pr_diff(ui);
            return;
        }
        ScrollArea::vertical()
            .id_salt(("pr", self.forge.epoch, self.forge.tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1050.));
                match self.forge.tab {
                    0 => self.conversation(ui, &item),
                    2 => self.check_list(ui, &item),
                    3 => self.manage_pr(ui, &item),
                    4 => self.review_guide(ui),
                    _ => {}
                }
            });
    }

    fn draw_comment(&mut self, ui: &mut Ui, item: &Value, inline: bool) {
        let id = s(item, "id");
        // Routing can restore a saved edit or reply. Leave the discussion readable meanwhile.
        let ready = self.pr_account_ready();
        let can_edit = item["canEdit"] == true;
        ui.push_id(id,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.strong(s(&item["author"],"login"));ui.weak(date(&item["createdAt"]));
                badge(ui,s(item,"reviewState"));
                if item["editedAt"].is_string(){ui.weak(tr("Edited", "수정됨"));}
                link(ui,tr("Original", "원문"),s(item,"url"));
                if can_edit && ui.add_enabled(ready, egui::Button::new(tr("Edit", "수정")).small()).clicked() {
                    self.forge.review.edit=json!({"id":id,"body":item["body"],"kind":if inline{"review-comment"}else{"issue-comment"}});
                }
            });
            if ready && can_edit && self.forge.review.edit["id"] == id {
                multiline(ui,&mut self.forge.review.edit,"body",tr("Comment", "댓글"),4);
                ui.horizontal_wrapped(|ui|{
                    if ui.button(tr("Save changes", "수정 저장")).clicked(){
                        self.mutate_forge("pullRequests.updateComment",json!({"commentId":id,"kind":self.forge.review.edit["kind"],"body":self.forge.review.edit["body"]}));
                    }
                    if ui.button(tr("Cancel", "취소")).clicked(){self.forge.review.edit=Value::Null;}
                });
            }else if !s(item,"body").is_empty(){let _=markdown::render(ui,s(item,"body"));}
            self.reactions(ui,item,Some(id));
        });
    }
    pub(super) fn discussion(&mut self, ui: &mut Ui, thread: &Value) {
        let id = s(thread, "id");
        ui.push_id(id, |ui| {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(path) = thread["path"].as_str() {
                        ui.code(format!(
                            "{}{}",
                            path,
                            thread["line"]
                                .as_u64()
                                .map(|n| format!(":{n}"))
                                .unwrap_or_default()
                        ));
                    }
                    if thread["isOutdated"] == true {
                        chip(ui, tr("Outdated", "이전 버전"), muted());
                    }
                    let resolved = thread["isResolved"] == true;
                    if resolved {
                        chip(ui, tr("Resolved", "해결됨"), success());
                    }
                    if thread["canResolve"] == true
                        && ui
                            .small_button(if resolved {
                                tr("Reopen", "다시 열기")
                            } else {
                                tr("Resolve", "해결")
                            })
                            .clicked()
                    {
                        self.mutate_forge(
                            "pullRequests.setThreadResolution",
                            json!({"threadId":id,"resolved":!resolved}),
                        );
                    }
                });
                for item in rows(thread, "comments") {
                    ui.separator();
                    self.draw_comment(ui, item, true);
                }
                if thread["nextCommentsCursor"].is_string()
                    && ui
                        .add_enabled(
                            !self.fetching(Task::ReviewReplies),
                            egui::Button::new(tr("Load more replies", "답글 더 보기")),
                        )
                        .clicked()
                {
                    self.forge.review.report["loading"] = json!(id);
                    let args = extend(
                        self.forge.reference.clone(),
                        json!({"threadId":id,"cursor":thread["nextCommentsCursor"]}),
                    );
                    self.fetch(Task::ReviewReplies, "pullRequests.threadComments", args);
                }
                let ready = self.pr_account_ready();
                let can_reply = self.forge.detail["capabilities"]["review"]["reply"] == true;
                if ready && can_reply && self.forge.review.edit["reply"] == id {
                    multiline(
                        ui,
                        &mut self.forge.review.edit,
                        "body",
                        tr("Reply", "답글"),
                        3,
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("Post reply", "답글 등록")).clicked() {
                            self.mutate_forge(
                                "pullRequests.replyToThread",
                                json!({"threadId":id,"body":self.forge.review.edit["body"]}),
                            );
                        }
                        if ui.button(tr("Cancel", "취소")).clicked() {
                            self.forge.review.edit = Value::Null;
                        }
                    });
                } else if can_reply
                    && ui
                        .add_enabled(ready, egui::Button::new(tr("Reply", "답글")).small())
                        .clicked()
                {
                    self.forge.review.edit = json!({"reply":id});
                }
            })
        });
    }
    fn conversation(&mut self, ui: &mut Ui, item: &Value) {
        let activity = self.forge.review.activity.clone();
        if self.fetching(Task::Activity) {
            ui.spinner();
        }
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(s(&item["author"], "login"));
                ui.weak(date(&item["createdAt"]));
                if !rows(item, "reviewers").is_empty() {
                    ui.weak(message!(
                        "Reviewers  {}",
                        "리뷰어  {}",
                        names(item, "reviewers", "login")
                    ));
                }
            });
            if s(item, "body").is_empty() {
                ui.weak(tr("No description provided.", "설명이 없습니다."));
            } else {
                let _ = markdown::render(ui, s(item, "body"));
            }
            self.reactions(ui, &activity, None);
        });
        if !rows(&activity, "commits").is_empty() {
            egui::CollapsingHeader::new(message!(
                "Commits   {}",
                "커밋   {}",
                rows(&activity, "commits").len()
            ))
            .id_salt(format!("커밋   {}", rows(&activity, "commits").len()))
            .show(ui, |ui| {
                for entry in rows(&activity, "commits") {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .small_button(s(entry, "oid").chars().take(7).collect::<String>())
                            .on_hover_text(tr("Copy SHA", "SHA 복사"))
                            .clicked()
                        {
                            ui.ctx().copy_text(s(entry, "oid").into());
                        }
                        ui.label(s(entry, "messageHeadline"));
                        ui.weak(date(&entry["committedDate"]));
                        if entry["additions"].is_number() {
                            ui.weak(format!("+{}  −{}", entry["additions"], entry["deletions"]));
                        }
                    });
                }
            });
        }
        ui.add_space(6.);
        for item in rows(&activity, "comments") {
            card(ui, |ui| self.draw_comment(ui, item, false));
        }
        for thread in rows(&activity, "reviewThreads")
            .iter()
            .chain(rows(&activity, "overviewThreads"))
        {
            self.discussion(ui, thread);
        }
        if activity["commentsTruncated"] == true || activity["reviewThreadsTruncated"] == true {
            ui.weak(tr(
                "Some comments are omitted.",
                "일부 댓글이 생략되었습니다.",
            ));
        }
        self.comment_box(ui);
    }
    fn check_list(&mut self, ui: &mut Ui, item: &Value) {
        let checks = rows(item, "checks");
        let succeeded = checks.iter().filter(|v| v["status"] == "success").count();
        let failed = checks.iter().filter(|v| v["status"] == "failure").count();
        card(ui, |ui| {
            if checks.is_empty() {
                ui.weak(tr(
                    "No checks reported yet.",
                    "아직 보고된 검사가 없습니다.",
                ));
            } else {
                ui.strong(message!(
                    "Total {}  ·  Passed {succeeded}  ·  Failed {failed}",
                    "전체 {}  ·  통과 {succeeded}  ·  실패 {failed}",
                    checks.len()
                ));
                ui.add(
                    egui::ProgressBar::new(succeeded as f32 / checks.len() as f32).fill(success()),
                );
            }
            if let Some(n) = item["workflowApprovalsRequired"]
                .as_u64()
                .filter(|v| *v > 0)
            {
                ui.colored_label(
                    error_color(),
                    message!("Awaiting approval   {n}", "실행 승인 대기 중   {n}"),
                );
            }
        });
        for check in checks {
            ui.horizontal_wrapped(|ui| {
                badge(ui, s(check, "status"));
                ui.strong(s(check, "name"));
                if check["required"] == true {
                    chip(ui, tr("Required", "필수"), accent());
                }
                link(ui, tr("Logs", "로그"), s(check, "url"));
            });
            if let Some(text) = check["description"].as_str() {
                ui.weak(text);
            }
            ui.separator();
        }
        if self
            .forge
            .last_update
            .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
            && !self.fetching(Task::Detail)
        {
            self.forge_reload();
        }
    }
    fn review_guide(&mut self, ui: &mut Ui) {
        if self.config["settings"]["reviewGuidesEnabled"] != true {
            card(ui, |ui| {
                ui.strong(tr("Review guide", "리뷰 가이드"));
                ui.label(tr("Generating a guide sends the changes in this pull request to the configured model to identify files and questions for review.", "생성을 누르면 이 PR의 변경 내용을 설정한 모델로 보내 검토할 파일과 질문을 정리합니다."));
                let locked = crate::settings::lock_note(
                    ui,
                    crate::settings::Policy::from_config(&self.config)
                        .setting("reviewGuidesEnabled"),
                );
                if ui
                    .add_enabled(
                        !locked,
                        egui::Button::new(tr("Enable review guides", "리뷰 가이드 사용")),
                    )
                    .clicked()
                {
                    self.load(
                        Job::Settings,
                        "server.updateSettings",
                        json!({"patch":{"reviewGuidesEnabled":true}}),
                    );
                }
            });
            return;
        }
        let data = self.forge.review.guide.clone();
        let generating = data["run"]["_tag"] == "Running";
        ui.horizontal_wrapped(|ui| {
            if generating || self.fetching(Task::Guide) || self.fetching(Task::ReadGuide) {
                ui.spinner();
            }
            if generating {
                ui.label(tr("Generating review guide", "리뷰 가이드 생성 중"));
            } else if ui
                .button(if data["guide"].is_object() {
                    tr("Regenerate", "다시 생성")
                } else {
                    tr("Generate review guide", "리뷰 가이드 생성")
                })
                .on_hover_text(tr(
                    "Sends the changes to the configured model",
                    "변경 내용을 설정한 모델로 보냅니다",
                ))
                .clicked()
            {
                self.fetch(
                    Task::Guide,
                    "pullRequests.generateReviewGuide",
                    self.forge.reference.clone(),
                );
            }
            if data["guide"].is_object() {
                ui.weak(format!(
                    "{}  ·  {}",
                    s(&data["guide"]["modelSelection"], "model"),
                    date(&data["guide"]["generatedAt"])
                ));
            }
        });
        if generating {
            ui.ctx().request_repaint_after(Duration::from_secs(2));
            if !self.fetching(Task::ReadGuide)
                && self
                    .forge
                    .review
                    .last_guide
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(2))
            {
                self.load_pr_tab();
            }
        }
        if data["run"]["_tag"] == "Failed" {
            ui.colored_label(error_color(), s(&data["run"], "detail"));
        }
        if !data["guide"].is_object() {
            return;
        }
        if data["guide"]["headSha"] != data["currentHeadSha"] {
            chip(
                ui,
                tr("Guide for a previous commit", "이전 커밋의 가이드"),
                error_color(),
            );
        }
        for (i, stop) in rows(&data["guide"], "stops").iter().enumerate() {
            card(ui, |ui| {
                ui.label(
                    RichText::new(format!("{}.  {}", i + 1, s(stop, "title")))
                        .size(17.)
                        .strong(),
                );
                let _ = markdown::render(ui, s(stop, "summary"));
                if stop["attention"].is_object() {
                    ui.colored_label(accent(), s(&stop["attention"], "note"));
                }
                for file in rows(stop, "files") {
                    ui.horizontal_wrapped(|ui| {
                        if ui.link(s(file, "path")).clicked() {
                            self.forge.tab = 1;
                            self.forge.review.report["chooseFile"] = file["path"].clone();
                            self.load_pr_tab();
                        }
                        ui.weak(s(file, "note"));
                    });
                }
                for excerpt in rows(stop, "excerpts") {
                    ui.code(format!(
                        "{}   {}–{}",
                        s(excerpt, "path"),
                        excerpt["start"],
                        excerpt["end"]
                    ));
                    ui.label(s(excerpt, "caption"));
                }
                for note in rows(stop, "notes") {
                    ui.strong(s(note, "title"));
                    ui.label(s(note, "body"));
                }
                for q in rows(stop, "questions").iter().filter_map(Value::as_str) {
                    ui.label(format!("•  {q}"));
                }
            });
        }
    }

    fn manage_pr(&mut self, ui: &mut Ui, item: &Value) {
        let rights = &item["viewerPermissions"];
        let account = s(&self.forge.review.identity, "viewer");
        if account.is_empty() {
            ui.weak(tr(
                "Verify your account to make changes.",
                "계정을 확인한 뒤 변경할 수 있습니다.",
            ));
            return;
        }
        ui.weak(message!("Using @{account}", "@{account} 계정 사용 중"));
        if rights["editChangeRequest"] == true {
            egui::CollapsingHeader::new(tr("Edit title and description", "제목 및 설명 수정"))
                .id_salt("제목 및 설명 수정")
                .show(ui, |ui| {
                    let edit = &mut self.forge.review.edit;
                    if edit["metadata"] != true {
                        *edit = fields(item, &["title", "body", "maintainerCanModify"]);
                        edit["metadata"] = json!(true);
                    }
                    text(ui, edit, "title", tr("Title", "제목"), f32::INFINITY);
                    multiline(ui, edit, "body", tr("Description", "설명"), 6);
                    let mut keys = vec!["title", "body"];
                    if rights["maintainerEdits"] == true {
                        checkbox(
                            ui,
                            edit,
                            "maintainerCanModify",
                            tr("Allow edits by maintainers", "관리자의 수정 허용"),
                        );
                        keys.push("maintainerCanModify");
                    }
                    if ui.button(tr("Save changes", "수정 저장")).clicked() {
                        let input = fields(edit, &keys);
                        self.mutate_forge("pullRequests.update", input);
                    }
                });
        }
        ui.add_space(6.);
        self.pr_actions(ui, item);
        let r = &self.forge.review;
        let labels = r.labels.clone();
        let reviewers = r.reviewers.clone();
        if rights["labels"] == true {
            caption(ui, tr("Labels", "라벨"));
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.fetching(Task::Labels) {
                        ui.spinner();
                    }
                    for candidate in rows(&labels, "candidates") {
                        let active = candidate["isApplied"] == true;
                        if ui
                            .selectable_label(active, s(candidate, "name"))
                            .on_hover_text(s(candidate, "description"))
                            .clicked()
                        {
                            self.mutate_forge(
                                "pullRequests.setLabels",
                                json!({"applied":!active,"labels":[candidate["name"]]}),
                            );
                        }
                    }
                    if labels["truncated"] == true {
                        ui.weak(tr("Showing some labels", "라벨 일부만 표시"));
                    }
                });
            });
        }
        if rights["requestReviewers"] == true {
            caption(ui, tr("Request reviewers", "리뷰어 지정"));
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let q = &mut self.forge.review.search;
                    let r = ui.add(
                        egui::TextEdit::singleline(q)
                            .hint_text(tr("Username or name", "계정 또는 이름"))
                            .desired_width(190.),
                    );
                    if ui.button(tr("Search", "검색")).clicked()
                        || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        let mut args = self.forge.reference.clone();
                        if !q.is_empty() {
                            args["query"] = json!(q);
                        }
                        self.fetch(Task::Reviewers, "pullRequests.reviewerCandidates", args);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if self.fetching(Task::Reviewers) {
                        ui.spinner();
                    }
                    for v in rows(&reviewers, "candidates") {
                        let on = v["isRequested"] == true;
                        if ui
                            .selectable_label(on, s(v, "login"))
                            .on_hover_text(s(v, "name"))
                            .clicked()
                        {
                            self.propose_forge(
                                "pullRequests.requestReviewers",
                                json!({"reviewers":[fields(v,&["id","kind"])],"requested":!on}),
                                Question::Reviewer {
                                    login: s(v, "login").to_owned(),
                                    remove: on,
                                },
                            );
                        }
                    }
                });
            });
        }
    }
    fn pr_actions(&mut self, ui: &mut Ui, item: &Value) {
        let rights = &item["viewerPermissions"];
        let stack = self.forge.review.stack.clone();
        let options = &mut self.forge.form;
        let mut action = None;
        card(ui, |ui| {
            caption(ui, tr("Pull request actions", "풀 리퀘스트 작업"));
            ui.horizontal_wrapped(|ui| {
                ui.weak(tr("Merge method", "병합 방식"));
                for name in rows(&item["capabilities"], "mergeMethods")
                    .iter()
                    .filter_map(Value::as_str)
                {
                    if item["mergeCapabilities"][name] == false {
                        continue;
                    }
                    if !options["mergeMethod"].is_string() {
                        options["mergeMethod"] = json!(name);
                    }
                    if ui
                        .selectable_label(options["mergeMethod"] == name, name)
                        .clicked()
                    {
                        options["mergeMethod"] = json!(name);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                if rows(rights, "actions").iter().any(|v| v == "update-branch") {
                    ui.weak(tr("Update branch", "브랜치 업데이트"));
                    for name in rows(rights, "updateMethods")
                        .iter()
                        .filter_map(Value::as_str)
                    {
                        if !options["updateMethod"].is_string() {
                            options["updateMethod"] = json!(name);
                        }
                        if ui
                            .selectable_label(options["updateMethod"] == name, name)
                            .clicked()
                        {
                            options["updateMethod"] = json!(name);
                        }
                    }
                }
            });
            if stack.is_object() {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    link(
                        ui,
                        &message!("Stack #{}", "스택 #{}", stack["number"]),
                        s(&stack, "url"),
                    );
                    ui.label(message!("Base  {}", "기준  {}", s(&stack, "base")));
                });
                for layer in rows(&stack, "layers") {
                    ui.horizontal_wrapped(|ui| {
                        badge(ui, s(layer, "state"));
                        ui.label(format!(
                            "#{}    {}",
                            layer["number"],
                            s(layer, "headBranch")
                        ));
                    });
                }
                checkbox(
                    ui,
                    options,
                    "stack",
                    tr(
                        "Include eligible pull requests in this stack",
                        "스택의 대상 PR을 함께 처리",
                    ),
                );
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                for name in rows(rights, "actions").iter().filter_map(Value::as_str) {
                    if options["stack"] == true
                        && !matches!(
                            name,
                            "merge" | "enable-auto-merge" | "disable-auto-merge" | "update-branch"
                        )
                    {
                        continue;
                    }
                    let label = match name {
                        "merge" => ("Merge", "병합"),
                        "close" => ("Close pull request", "PR 닫기"),
                        "reopen" => ("Reopen", "다시 열기"),
                        "draft" => ("Convert to draft", "초안 전환"),
                        "ready" => ("Ready for review", "리뷰 준비 완료"),
                        "update-branch" => ("Update branch", "브랜치 업데이트"),
                        "delete-branch" => ("Delete remote branch", "원격 브랜치 삭제"),
                        "revert" => ("Create revert pull request", "되돌리기 PR 생성"),
                        "enable-auto-merge" => ("Enable auto-merge", "자동 병합 설정"),
                        "disable-auto-merge" => ("Disable auto-merge", "자동 병합 해제"),
                        "approve-workflows" => ("Approve workflow runs", "워크플로 실행 승인"),
                        _ => continue,
                    };
                    if ui.button(tr(label.0, label.1)).clicked() {
                        action = Some((name, label));
                    }
                }
                if rows(rights, "actions").is_empty() {
                    ui.weak(tr("No actions available.", "가능한 작업이 없습니다."));
                }
            });
        });
        if let Some((name, label)) = action {
            let mut body = fields(options, &["mergeMethod", "updateMethod"]);
            body["action"] = json!(name);
            if let Some(sha) = item["headSha"].as_str() {
                body["expectedHeadSha"] = json!(sha);
            }
            if options["stack"] == true && stack.is_object() {
                body["stackNumber"] = stack["number"].clone();
                let mut heads = vec![];
                for layer in rows(&stack, "layers") {
                    if layer["state"] != "merged" {
                        heads.push(fields(layer, &["number", "headSha"]));
                    }
                    if layer["number"] == item["number"] {
                        break;
                    }
                }
                body["expectedStackHeads"] = Value::Array(heads);
            }
            let question = Question::Action {
                repo: s(item, "repository").to_owned(),
                number: item["number"].to_string(),
                stack: body["stackNumber"]
                    .is_number()
                    .then(|| body["stackNumber"].to_string()),
                label,
            };
            self.propose_forge("pullRequests.runAction", body, question);
        }
    }
}
