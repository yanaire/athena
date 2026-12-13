use super::*;

impl Forge {
    pub(crate) fn awaiting_link(&self) -> bool {
        self.pending_link.is_some()
    }

    // Read before launching and again *before* switch() clears this visit.
    // The existing pending link owns its payload. Do not copy it into a ticket.
    pub(crate) fn link_visit(&self, project: &str) -> Option<u64> {
        let (kind, keys): (_, &[&str]) = match self.page {
            Page::Issues => ("thread.issue.link", &["host", "tracker", "scope", "key"]),
            Page::Pulls => (
                "thread.pull-request.link",
                &["host", "repository", "number"],
            ),
            _ => return None,
        };
        if self.reference["projectId"] != project || s(&self.detail, "url").trim().is_empty() {
            return None;
        }
        if let Some(link) = &self.pending_link
            && (link["type"] != kind
                || link["url"] != self.detail["url"]
                || (self.page == Page::Issues && link["projectId"] != project)
                || keys
                    .iter()
                    .any(|&key| link[key].is_null() || link[key] != self.reference[key]))
        {
            return None;
        }
        Some(self.epoch)
    }
}

impl App {
    pub(super) fn fetch_list(&mut self, more: bool) {
        let pulls = self.forge.pr();
        let f = &self.forge;
        let mut body = json!({"state":f.state,"involvement":f.involvement,"limit":40});
        if !f.project.is_empty() {
            body["projectId"] = json!(f.project);
        }
        if !f.query.trim().is_empty() {
            body["query"] = json!(f.query.trim());
        }
        if more {
            body["cursors"] = f.result["nextCursors"].clone();
        }
        let filters = &f.filters;
        let labels = csv(filters, "labels");
        if pulls {
            let mut extra = json!({});
            for key in ["author", "draft", "checks", "review"] {
                if !s(filters, key).trim().is_empty() {
                    extra[key] = filters[key].clone();
                }
            }
            if !labels.is_empty() {
                extra["labels"] = json!(labels.into_iter().map(|v| vec![v]).collect::<Vec<_>>());
            }
            if extra != json!({}) {
                body["filters"] = extra;
            }
        } else {
            if !labels.is_empty() {
                body["labels"] = json!(labels);
            }
            if !s(filters, "assignee").trim().is_empty() {
                body["assignee"] = filters["assignee"].clone();
            }
            body["sort"] = json!(if filters["created"] == true {
                "created"
            } else {
                "updated"
            });
        }
        self.fetch(
            if more { Task::Page } else { Task::List },
            if pulls {
                "pullRequests.list"
            } else {
                "issues.list"
            },
            body,
        );
    }
    pub fn select_entry(&mut self, v: &Value) {
        self.forge.clear_detail();
        self.forge.reference = if self.forge.pr() {
            fields(v, &["projectId", "repository", "host", "number"])
        } else {
            fields(v, &["projectId", "tracker", "host", "scope", "key"])
        };
        if !self.forge.pr() {
            self.forge.open_draft();
        }
        self.forge_reload();
    }
    pub(super) fn fetch_links(&mut self) {
        self.fetch(
            Task::Linked,
            if self.forge.pr() {
                "pullRequests.linkedThreads"
            } else {
                "issues.linkedThreads"
            },
            self.forge.reference.clone(),
        );
    }
    pub(super) fn fetch_entry(&mut self) {
        let v = self.forge.reference.clone();
        if self.forge.pr() {
            self.fetch(Task::Identity, "pullRequests.routing", v.clone());
            self.fetch(Task::Detail, "pullRequests.detail", v.clone());
            self.load_pr_tab();
        } else {
            self.fetch(Task::Detail, "issues.detail", v);
        }
        self.fetch_links();
    }
    fn filters(&mut self, ui: &mut Ui) {
        let pulls = self.forge.pr();
        let mut search = false;
        ui.horizontal_wrapped(|ui| {
            let query = &mut self.forge.query;
            let response = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text(if pulls {
                        tr("PR number or title", "PR 번호 또는 제목")
                    } else {
                        tr("Issue number or search terms", "이슈 번호 또는 검색어")
                    })
                    .desired_width((ui.available_width() - 220.).clamp(124., 360.)),
            );
            search |= response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            search |= button(ui, Icon::Search, tr("Search", "검색"), false).clicked();
            let toggle = self.forge.filters["visible"] == true;
            if ui.selectable_label(toggle, tr("Filters", "필터")).clicked() {
                self.forge.filters["visible"] = json!(!toggle);
            }
            if !pulls && button(ui, Icon::Plus, tr("New issue", "새 이슈"), false).clicked() {
                self.new_issue();
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (key, label) in [
                ("open", tr("Open", "열림")),
                ("closed", tr("Closed", "닫힘")),
                ("merged", tr("Merged", "병합됨")),
                ("all", tr("All", "전체")),
            ] {
                if key == "merged" && !pulls {
                    continue;
                }
                search |= ui
                    .selectable_value(&mut self.forge.state, key.to_owned(), label)
                    .changed();
            }
            ui.separator();
            let mut options = vec![
                ("all", tr("Any involvement", "모든 관계")),
                ("authored", tr("Created by me", "내가 작성")),
            ];
            if pulls {
                options.push(("reviewing", tr("Review requested", "리뷰 요청받음")));
            } else {
                options.extend([
                    ("assigned", tr("Assigned to me", "내게 할당")),
                    ("mentioned", tr("Mentioned me", "나를 언급")),
                ]);
            }
            let choice = options
                .iter()
                .find(|(name, _)| self.forge.involvement == *name)
                .map(|v| v.1)
                .unwrap_or("");
            egui::ComboBox::from_id_salt("involvement")
                .selected_text(choice)
                .width(125.)
                .show_ui(ui, |ui| {
                    for (key, label) in options {
                        search |= ui
                            .selectable_value(&mut self.forge.involvement, key.to_owned(), label)
                            .changed();
                    }
                });
        });
        if self.forge.filters["visible"] == true {
            let f = &mut self.forge.filters;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    text(
                        ui,
                        f,
                        "labels",
                        tr("Labels, comma-separated", "라벨 · 쉼표로 구분"),
                        180.,
                    );
                    if pulls {
                        text(ui, f, "author", tr("Author", "작성자"), 140.);
                        checkbox(ui, f, "hideDraft", tr("Hide drafts", "초안 숨기기"));
                        f["draft"] = json!(if f["hideDraft"] == true { "hide" } else { "" });
                        for (id, label) in [
                            ("", tr("All checks", "모든 CI")),
                            ("passing", tr("Passing", "통과")),
                            ("failing", tr("Failing", "실패")),
                        ] {
                            if ui.selectable_label(s(f, "checks") == id, label).clicked() {
                                f["checks"] = json!(id);
                            }
                        }
                    } else {
                        text(ui, f, "assignee", tr("Assignees", "담당자"), 140.);
                        checkbox(ui, f, "created", tr("Newest", "생성일순"));
                    }
                    if ui.button(tr("Clear", "지우기")).clicked() {
                        *f = json!({});
                        self.forge.query.clear();
                        search = true;
                    }
                    search |= ui.button(tr("Apply", "적용")).clicked();
                });
            });
        }
        if search {
            self.forge.loading_error.clear();
            self.fetch_list(false);
        }
    }
    pub(super) fn inbox(&mut self, ui: &mut Ui) {
        self.filters(ui);
        ui.add_space(6.);
        let busy = self.fetching(Task::List);
        let count = rows(&self.forge.result, "entries").len();
        ui.horizontal(|ui| {
            caption(
                ui,
                &format!(
                    "{}  ·  {count}",
                    if self.forge.pr() {
                        tr("Pull requests", "풀 리퀘스트")
                    } else {
                        tr("Issues", "이슈")
                    }
                ),
            );
            if busy {
                ui.spinner();
            }
        });
        ui.separator();
        let mut selected = None;
        let mut load_more = false;
        ScrollArea::vertical().id_salt(("forge-items",self.forge.page)).auto_shrink([false,false]).show(ui,|ui|{
            for error in rows(&self.forge.result,"errors"){
                ui.colored_label(error_color(),format!("{}   {}",s(error,"projectTitle"),s(error,"message")));
            }
            if !busy&&count==0{
                let connected=if self.forge.pr(){!rows(&self.forge.result,"providers").is_empty()}else{!rows(&self.forge.result,"scopes").is_empty()};
                ui.add_space(42.);
                ui.vertical_centered(|ui|{
                    let (r,_)=ui.allocate_exact_size(vec2(38.,38.),egui::Sense::hover());
                    ui.painter().circle_filled(r.center(),18.,pale());
                    icon(ui,r.center(),if self.forge.pr(){Icon::Pull}else{Icon::Issue},accent());
                    ui.add_space(10.);
                    let title=if connected{tr("No matching results", "조건에 맞는 항목이 없습니다")}else{tr("No repositories connected", "연결된 저장소가 없습니다")};
                    ui.label(RichText::new(title).size(18.).strong());
                    if connected{
                        if ui.button(tr("Show all", "전체 보기")).clicked(){
                            self.forge.query.clear();self.forge.filters=json!({});self.forge.state="all".into();self.forge.involvement="all".into();self.fetch_list(false);
                        }
                    }else{
                        ui.colored_label(muted(),if self.forge.pr(){tr("Open a project with a Git remote.", "Git 원격 저장소가 있는 프로젝트를 열어 주세요.")}else{tr("Open a project with a Git remote or connect a Linear or Jira account.", "Git 원격 저장소가 있는 프로젝트를 열거나 Linear 또는 Jira 계정을 연결하세요.")});
                        if ui.button(tr("Open repositories and accounts", "저장소 및 계정 열기")).clicked(){self.open_forge(Page::Source);}
                    }
                });
            }
            for item in rows(&self.forge.result,"entries"){
                let pr=self.forge.pr();
                ui.push_id((s(item,"projectId"),s(item,"url")),|ui|{
                    let response=Frame::new().inner_margin(Margin::symmetric(8,11)).show(ui,|ui|{
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui|{
                            let (r,_)=ui.allocate_exact_size(vec2(22.,24.),egui::Sense::hover());
                            let open=item["state"]=="open"||item["state"]["category"]=="open";
                            icon(ui,r.center(),if pr{Icon::Pull}else{Icon::Issue},if open{success()}else{muted()});
                            ui.vertical(|ui|{
                                ui.add(egui::Label::new(RichText::new(s(item,"title")).size(15.).strong().color(ink())).truncate());
                                ui.horizontal_wrapped(|ui|{
                                    if pr{
                                        badge(ui,if item["isDraft"]==true{"draft"}else{s(item,"state")});
                                        ui.weak(format!("{} #{}",s(item,"repository"),item["number"]));
                                        badge(ui,s(item,"checksState"));badge(ui,s(item,"reviewDecision"));
                                        if item["additions"]!=0||item["deletions"]!=0{
                                            ui.colored_label(success(),format!("+{}",item["additions"]));ui.colored_label(error_color(),format!("−{}",item["deletions"]));
                                        }
                                    }else{
                                        badge(ui,s(&item["state"],"category"));
                                        ui.weak(format!("{}  {}",s(item,"scope"),s(item,"displayKey")));
                                        if item["commentCount"]!=0{ui.weak(message!("Comments: {}","댓글 {}",item["commentCount"]));}
                                    }
                                    for v in rows(item,"labels").iter().take(3){chip(ui,s(v,"name"),accent());}
                                    if item["author"].is_object(){ui.weak(format!("@{}",s(&item["author"],"login")));}
                                    ui.weak(date(&item["updatedAt"]));
                                });
                            });
                        });
                    }).response;
                    let click=ui.interact(response.rect,response.id.with("choose"),egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if click.hovered(){ui.painter().rect_stroke(response.rect,8,Stroke::new(1_f32,accent()),egui::StrokeKind::Inside);}
                    if click.clicked(){selected=Some(item.clone());}
                    ui.separator();
                });
            }
            if self.forge.result["nextCursors"].as_object().is_some_and(|x|!x.is_empty()){
                load_more=ui.add_enabled(!self.fetching(Task::Page),egui::Button::new(tr("Load more", "더 보기"))).clicked();
            }
        });
        if load_more {
            self.fetch_list(true);
        }
        if let Some(item) = selected {
            self.select_entry(&item);
        }
    }
    pub(super) fn thread_links(&mut self, ui: &mut Ui) {
        let links = rows(&self.forge.linked, "threads").to_vec();
        let connected = links.iter().any(|v| v["id"] == self.thread);
        let pr = self.forge.pr();
        let kind = if pr { "pull-request" } else { "issue" };
        let mut data = if pr {
            fields(&self.forge.reference, &["host", "repository", "number"])
        } else {
            fields(&self.forge.reference, &["host", "tracker", "key", "scope"])
        };
        data["source"] = json!("manual");
        data["url"] = self.forge.detail["url"].clone();
        if !pr {
            for k in ["title", "projectId", "displayKey"] {
                data[k] = self.forge.detail[k].clone();
            }
        }
        ui.horizontal_wrapped(|ui|{
            ui.add_enabled_ui(!self.thread.is_empty()&&!self.fetching(Task::Link),|ui|{
                if button(ui,Icon::Chat,if connected{tr("Unlink", "연결 해제")}else{tr("Link to current thread", "현재 대화에 연결")},connected).clicked(){
                    data["type"]=json!(format!("thread.{kind}.{}",if connected{"unlink"}else{"link"}));
                    data["threadId"]=json!(self.thread);data["commandId"]=json!(id());
                    self.fetch(Task::Link,"orchestration.dispatchCommand",data.clone());
                }
            });
            if button(ui,Icon::Plus,tr("New thread", "새 대화"),false).clicked()&&!self.jobs.busy(Job::Create){
                data["type"]=json!(format!("thread.{kind}.link"));
                let project=s(&self.forge.reference,"projectId").to_owned();
                self.create(project);
                if self.jobs.busy(Job::Create){self.forge.pending_link=Some(data.clone());}
            }
            for row in &links{
                if ui.small_button(s(row,"title")).on_hover_text(tr("Open linked thread", "연결된 대화 열기")).clicked(){
                    self.archived=row["archivedAt"].is_string();self.switch(s(row,"projectId").into(),s(row,"id").into());
                }
            }
            if pr&&connected{
                let watching=rows(&self.detail["thread"],"pullRequests").iter().any(|r|r["number"]==data["number"]&&r["repository"]==data["repository"]&&r["host"]==data["host"]&&r["watch"].is_object());
                let mut watch=|ui:&mut Ui,until:&str,name:&str|{
                    if ui.button(name).clicked(){
                        let fields=extend(data.clone(),json!({"type":"thread.pull-request.watch","threadId":self.thread,"commandId":id(),"until":until,"watching":!watching,
                            "checksPending":rows(&self.forge.detail,"checks").iter().any(|v|v["status"]=="pending")}));
                        self.fetch(Task::Link,"orchestration.dispatchCommand",fields);
                    }
                };
                if watching{watch(ui,"checks",tr("Stop watching", "감시 중지"));}else{watch(ui,"checks",tr("Watch CI", "CI 감시"));watch(ui,"merged",tr("Watch until merged", "병합까지 감시"));}
            }
        });
    }
    pub fn finish_forge_thread(&mut self, success: bool) {
        if let Some(link) = self.forge.pending_link.take().filter(|_| success) {
            let url = s(&link, "url");
            if self.draft.text.is_empty() {
                self.draft.text = format!("{url}\n\n");
            }
            self.command(Job::Mutate, link);
        }
    }
}
