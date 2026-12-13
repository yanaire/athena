use super::*;

fn scope(v: &Value) -> String {
    format!("{}   ·   {}", s(v, "tracker"), s(v, "scope"))
}
fn template(v: &Value) -> Value {
    let mut result = fields(v, &["title", "body"]);
    for key in ["labels", "assignees"] {
        result[key] = json!(
            rows(v, key)
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    result["template"] = v["key"].clone();
    result
}

impl App {
    pub(super) fn new_issue(&mut self) {
        let Some(first) = rows(&self.forge.result, "scopes").first().cloned() else {
            self.forge.loading_error = Banner::Local(
                "Connect a repository or issue tracker first.",
                "저장소나 이슈 계정을 먼저 연결하세요.",
            );
            return;
        };
        self.issue_scope(first);
    }
    fn issue_scope(&mut self, scope: Value) {
        self.forge.clear_detail();
        self.forge.editor = Some(json!({}));
        self.forge.reference = scope.clone();
        self.forge.open_draft();
        self.fetch(Task::Templates, "issues.templates", scope.clone());
        self.fetch(Task::Candidates, "issues.candidates", scope);
    }
    pub(super) fn issue_editor(&mut self, ui: &mut Ui) {
        let creating = self.forge.reference["key"].is_null();
        let mut editor = self.forge.editor.take().unwrap_or_default();
        let mut selected = None;
        let mut cancel = false;
        let mut submit = false;
        ScrollArea::vertical()
            .id_salt("edit-issue")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(920.));
                ui.label(
                    RichText::new(if creating {
                        tr("New issue", "새 이슈")
                    } else {
                        tr("Edit issue", "이슈 수정")
                    })
                    .size(21.)
                    .strong(),
                );
                if creating {
                    ui.horizontal_wrapped(|ui| {
                        egui::ComboBox::from_id_salt("issue-scope")
                            .width(230.)
                            .selected_text(scope(&self.forge.reference))
                            .show_ui(ui, |ui| {
                                for target in rows(&self.forge.result, "scopes") {
                                    if ui
                                        .selectable_label(
                                            target == &self.forge.reference,
                                            scope(target),
                                        )
                                        .clicked()
                                        && target != &self.forge.reference
                                    {
                                        selected = Some(target.clone());
                                    }
                                }
                            });
                        if self.fetching(Task::Templates) {
                            ui.spinner();
                        }
                        for item in rows(&self.forge.templates, "templates") {
                            if ui
                                .selectable_label(
                                    editor["template"] == item["key"],
                                    s(item, "name"),
                                )
                                .on_hover_text(s(item, "about"))
                                .clicked()
                            {
                                editor = template(item);
                            }
                        }
                        for entry in rows(&self.forge.templates, "externalTemplates") {
                            link(ui, s(entry, "name"), s(entry, "url"));
                        }
                    });
                    if self.forge.templates["blankIssuesEnabled"] == false
                        && editor["template"].is_null()
                    {
                        ui.colored_label(accent(), tr("Choose a template from this repository.", "이 저장소에서 제공하는 양식을 선택하세요."));
                    }
                }
                ui.add_space(6.);
                card(ui, |ui| {
                    caption(ui, tr("Title", "제목"));
                    text(
                        ui,
                        &mut editor,
                        "title",
                        tr("What needs attention?", "무엇을 다뤄야 하나요?"),
                        f32::INFINITY,
                    );
                    ui.horizontal(|ui| {
                        caption(ui, tr("Description", "설명"));
                        checkbox(ui, &mut editor, "preview", tr("Preview", "미리보기"));
                    });
                    if editor["preview"] == true {
                        let _ = markdown::render(ui, s(&editor, "body"));
                    } else {
                        multiline(
                            ui,
                            &mut editor,
                            "body",
                            tr("Describe the problem, steps to reproduce it, and what you expected.", "문제, 재현 방법, 기대 결과 등을 작성하세요."),
                            9,
                        );
                    }
                    for (k, heading) in [("labels", tr("Labels", "라벨")), ("assignees", tr("Assignees", "담당자"))] {
                        if !creating && self.forge.detail["viewerPermissions"][k] == false {
                            continue;
                        }
                        caption(ui, heading);
                        text(ui, &mut editor, k, tr("Separate with commas", "쉼표로 구분"), f32::INFINITY);
                        let mut values = csv(&editor, k);
                        ui.horizontal_wrapped(|ui| {
                            for item in rows(&self.forge.candidates, k).iter().take(20) {
                                let key = if k == "labels" {
                                    s(item, "name")
                                } else {
                                    s(item, "login")
                                };
                                let active = values.iter().any(|n| n.eq_ignore_ascii_case(key));
                                if ui.selectable_label(active, key).clicked() {
                                    if active {
                                        values.retain(|n| !n.eq_ignore_ascii_case(key));
                                    } else {
                                        values.push(key.to_owned());
                                    }
                                    editor[k] = json!(values.join(", "));
                                }
                            }
                        });
                    }
                    if self.forge.candidates["assigneeSearch"] == true
                        || self.forge.candidates["truncated"] == true
                    {
                        ui.horizontal_wrapped(|ui| {
                            text(ui, &mut editor, "search", tr("Assignee name", "담당자 이름"), 180.);
                            if ui.button(tr("Find assignee", "담당자 검색")).clicked() {
                                let args = extend(
                                    fields(
                                        &self.forge.reference,
                                        &["projectId", "host", "tracker", "scope"],
                                    ),
                                    json!({"query":s(&editor,"search")}),
                                );
                                self.fetch(Task::Candidates, "issues.candidates", args);
                            }
                        });
                    }
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        let valid = !s(&editor, "title").trim().is_empty()
                            && (!creating
                                || self.forge.templates["blankIssuesEnabled"] != false
                                || editor["template"].is_string());
                        submit = ui
                            .add_enabled(
                                valid
                                    && !self.fetching(Task::Write)
                                    && !self.fetching(Task::Templates),
                                egui::Button::new(if creating {
                                    tr("Create issue", "이슈 등록")
                                } else {
                                    tr("Save changes", "수정 저장")
                                }),
                            )
                            .clicked();
                        cancel = ui.button(tr("Cancel", "취소")).clicked();
                    });
                });
            });
        if cancel {
            if creating {
                self.forge.clear_detail();
            }
        } else if let Some(scope) = selected {
            self.forge.editor = Some(editor);
            self.issue_scope(scope);
        } else {
            if submit {
                let mut body = json!({"title":s(&editor,"title").trim(),"body":s(&editor,"body")});
                for k in ["labels", "assignees"] {
                    let before = names(
                        &self.forge.detail,
                        k,
                        if k == "labels" { "name" } else { "login" },
                    );
                    if creating
                        || self.forge.detail["viewerPermissions"][k] != false
                            && s(&editor, k) != before
                    {
                        body[k] = json!(csv(&editor, k));
                    }
                }
                self.forge.editor = Some(editor.clone());
                self.mutate_forge(
                    if creating {
                        "issues.create"
                    } else {
                        "issues.update"
                    },
                    body,
                );
            }
            self.forge.editor = Some(editor);
        }
    }

    pub(super) fn reactions(&mut self, ui: &mut Ui, item: &Value, subject: Option<&str>) {
        let supported = self.forge.detail["capabilities"]["reactions"] == true;
        if !supported && rows(item, "reactions").is_empty() {
            return;
        }
        let mut change = None;
        ui.horizontal_wrapped(|ui| {
            let all = [
                ("thumbs-up", tr("Thumbs up", "좋아요")),
                ("thumbs-down", tr("Thumbs down", "아쉬워요")),
                ("heart", tr("Heart", "마음")),
                ("laugh", tr("Laugh", "웃음")),
                ("hooray", tr("Hooray", "축하")),
                ("confused", tr("Confused", "혼란")),
                ("rocket", tr("Rocket", "로켓")),
                ("eyes", tr("Eyes", "관심")),
            ];
            for row in rows(item, "reactions") {
                let key = s(row, "content");
                let title = all.iter().find(|(v, _)| *v == key).map_or(key, |v| v.1);
                let active = row["viewerHasReacted"] == true;
                let people = rows(row, "actors")
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                if ui
                    .selectable_label(active, format!("{title} {}", row["count"]))
                    .on_hover_text(people)
                    .clicked()
                    && supported
                {
                    change = Some((key, !active));
                }
            }
            if supported {
                ui.menu_button(tr("Add reaction", "반응 추가"), |ui| {
                    for (key, title) in all {
                        if ui.button(title).clicked() {
                            change = Some((key, true));
                            ui.close();
                        }
                    }
                });
            }
        });
        if let Some((key, reacted)) = change {
            let mut args = json!({"content":key,"reacted":reacted});
            if let Some(id) = subject {
                args["subjectId"] = json!(id);
            }
            self.mutate_forge(
                if self.forge.pr() {
                    "pullRequests.setReaction"
                } else {
                    "issues.react"
                },
                args,
            );
        }
    }
    pub(super) fn comment_box(&mut self, ui: &mut Ui) {
        if self.forge.detail["viewerPermissions"]["comment"] == false {
            return;
        }
        card(ui, |ui| {
            caption(ui, tr("New comment", "새 댓글"));
            // First-time PR routing can still replace the form with a saved comment.
            if self.forge.pr() && !self.pr_account_ready() {
                ui.weak(
                    if self.fetching(Task::Identity) || self.fetching(Task::Detail) {
                        tr(
                            "Verifying your account before you can comment…",
                            "댓글 작성 전 계정을 확인하고 있습니다…",
                        )
                    } else {
                        tr(
                            "Refresh to verify your account and leave a comment.",
                            "댓글을 작성하려면 새로고침하여 계정을 확인하세요.",
                        )
                    },
                );
                return;
            }
            multiline(
                ui,
                &mut self.forge.form,
                "comment",
                tr(
                    "Write a comment · Markdown supported",
                    "내용 입력 · Markdown 지원",
                ),
                3,
            );
            let internal = self.forge.detail["commentAudiences"] == true;
            if internal {
                checkbox(
                    ui,
                    &mut self.forge.form,
                    "internal",
                    tr("Add as an internal note", "내부 메모로 작성"),
                );
            }
            let text = s(&self.forge.form, "comment").trim();
            if ui
                .add_enabled(
                    !text.is_empty() && !self.fetching(Task::Write),
                    egui::Button::new(tr("Comment", "댓글 등록")),
                )
                .clicked()
            {
                let mut params = json!({"body":text});
                if internal {
                    params["audience"] = json!(if self.forge.form["internal"] == true {
                        "internal"
                    } else {
                        "public"
                    });
                }
                self.mutate_forge(
                    if self.forge.pr() {
                        "pullRequests.comment"
                    } else {
                        "issues.comment"
                    },
                    params,
                );
            }
        });
    }
    pub(super) fn issue_view(&mut self, ui: &mut Ui) {
        let item = self.forge.detail.clone();
        ScrollArea::vertical().id_salt(("issue-detail",self.forge.epoch)).auto_shrink([false,false]).show(ui,|ui|{
            ui.set_max_width(ui.available_width().min(980.));
            ui.horizontal_wrapped(|ui|{
                badge(ui,s(&item["state"],"category"));
                link(ui,&format!("{}  {}",s(&item,"scope"),s(&item,"displayKey")),s(&item,"url"));
                if ui.small_button(tr("Copy link", "주소 복사")).clicked(){ui.ctx().copy_text(s(&item,"url").into());}
                if item["viewerPermissions"]["setState"]==true{
                    ui.menu_button(s(&item["state"],"name"),|ui|{
                        for state in rows(&item,"states"){
                            if ui.selectable_label(state["name"]==item["state"]["name"],s(state,"name")).clicked(){
                                self.mutate_forge("issues.setState",json!({"state":state["name"]}));ui.close();
                            }
                        }
                    });
                }
                if item["viewerPermissions"]["edit"]==true&&ui.button(tr("Edit", "수정")).clicked(){
                    self.forge.editor=Some(json!({"title":item["title"],"body":item["body"],"labels":names(&item,"labels","name"),
                        "assignees":names(&item,"assignees","login")}));
                    self.fetch(Task::Candidates,"issues.candidates",fields(&self.forge.reference,&["projectId","tracker","scope","host"]));
                }
            });
            ui.label(RichText::new(s(&item,"title")).size(22.).strong());
            ui.horizontal_wrapped(|ui|{
                ui.weak(format!("{}   ·   {}",s(&item["author"],"login"),date(&item["createdAt"])));
                if !rows(&item,"assignees").is_empty(){ui.weak(message!("Assigned to   {}","담당   {}",names(&item,"assignees","login")));}
                for l in rows(&item,"labels"){chip(ui,s(l,"name"),accent());}
            });
            self.thread_links(ui);
            ui.add_space(8.);
            card(ui,|ui|{
                if s(&item,"body").is_empty(){ui.weak(tr("No description provided.", "설명이 없습니다."));}else{let _=markdown::render(ui,s(&item,"body"));}
                self.reactions(ui,&item,None);
            });
            if !rows(&item,"linkedPullRequests").is_empty(){
                caption(ui,tr("Linked pull requests", "연결된 풀 리퀘스트"));
                for pr in rows(&item,"linkedPullRequests"){
                    ui.horizontal_wrapped(|ui|{
                        badge(ui,s(pr,"state"));
                        let name=format!("{} #{}   {}",s(pr,"repository"),pr["number"],s(pr,"title"));
                        if ui.link(name).clicked(){
                            self.forge.page=Page::Pulls;self.forge.result=Value::Null;self.forge.involvement="all".into();
                            self.select_entry(&json!({"projectId":item["projectId"],"number":pr["number"],"repository":pr["repository"]}));
                        }
                        link(ui,tr("View on web", "웹에서 보기"),s(pr,"url"));
                    });
                }
            }
            if !rows(&item,"events").is_empty(){
                egui::CollapsingHeader::new(message!("Activity  {}","변경 기록  {}",rows(&item,"events").len())).id_salt(format!("변경 기록  {}",rows(&item,"events").len())).show(ui,|ui|{
                    for event in rows(&item,"events"){
                        ui.horizontal_wrapped(|ui|{
                            ui.weak(date(&event["createdAt"]));ui.strong(s(&event["actor"],"login"));
                            ui.label(match s(event,"kind"){"closed"=>tr("closed", "닫음"),"reopened"=>tr("reopened", "다시 열었음"),"assigned"=>tr("assigned", "담당자 지정"),"unassigned"=>tr("unassigned", "담당자 해제"),
                                "labeled"=>tr("added a label", "라벨 추가"),"unlabeled"=>tr("removed a label", "라벨 삭제"),"renamed"=>tr("renamed", "제목 변경"),"state-changed"=>tr("changed the status", "상태 변경"),_=>tr("referenced", "참조")});
                            ui.label(s(event,"detail"));
                            if let Some(url)=event["reference"]["url"].as_str(){link(ui,tr("Open original", "원문 열기"),url);}
                        });
                    }
                });
            }
            ui.add_space(8.);
            caption(ui,&message!("Comments  ·  {}","댓글  ·  {}",item["commentCount"]));
            if item["commentsUnavailable"]==true{ui.weak(tr("Could not load comments.", "댓글을 불러오지 못했습니다."));}
            if item["commentsCursor"].is_string()&&ui.add_enabled(!self.fetching(Task::Comments),egui::Button::new(tr("Load more comments", "댓글 더 보기"))).clicked(){
                self.fetch(Task::Comments,"issues.comments",extend(self.forge.reference.clone(),json!({"cursor":item["commentsCursor"]})));
            }
            for comment in rows(&item,"comments"){
                ui.push_id(s(comment,"id"),|ui|card(ui,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        ui.strong(s(&comment["author"],"login"));ui.weak(date(&comment["createdAt"]));
                        if comment["internal"]==true{chip(ui,tr("Internal", "내부"),accent());}
                        link(ui,tr("Original", "원문"),s(comment,"url"));
                    });
                    let _=markdown::render(ui,s(comment,"body"));self.reactions(ui,comment,comment["id"].as_str());
                }));
            }
            self.comment_box(ui);
        });
    }
}
