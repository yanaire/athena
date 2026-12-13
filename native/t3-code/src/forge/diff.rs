use super::*;

fn hunk(line: &str) -> Option<(usize, usize)> {
    let mut parts = line.strip_prefix("@@ ")?.split_whitespace();
    let mut number = |sign| {
        parts
            .next()?
            .strip_prefix(sign)?
            .split(',')
            .next()?
            .parse::<usize>()
            .ok()
    };
    Some((number('-')?, number('+')?))
}

#[derive(Default)]
struct Lines {
    old: usize,
    new: usize,
    valid: bool,
}
impl Lines {
    fn position(&mut self, line: &str) -> Option<Value> {
        if line.starts_with("@@") {
            self.valid = false;
            if let Some((old, new)) = hunk(line) {
                self.old = old;
                self.new = new;
                self.valid = true;
            }
            return None;
        }
        if !self.valid {
            return None;
        }
        let (old, new) = (self.old, self.new);
        let pos = match line.as_bytes().first()? {
            b'+' => {
                self.new += 1;
                json!({"kind":"added","newLine":new})
            }
            b'-' => {
                self.old += 1;
                json!({"kind":"deleted","oldLine":old})
            }
            b' ' => {
                self.new += 1;
                self.old += 1;
                json!({"kind":"context","oldLine":old,"newLine":new,"side":"right"})
            }
            _ => return None,
        };
        Some(pos)
    }
}
fn position_label(pos: &Value) -> String {
    if pos["kind"] == "deleted" || pos["side"] == "left" {
        format!("−{}", pos["oldLine"])
    } else {
        format!("+{}", pos["newLine"])
    }
}

impl App {
    pub(super) fn load_diff_blob(&mut self) {
        let r = &mut self.forge.review;
        let file = &r.files[r.file];
        if !file.is_object() {
            return;
        }
        r.blob = Value::Null;
        let args = extend(
            self.forge.reference.clone(),
            json!({"changeType":file["changeType"],"oldPath":file["previousPath"],"newPath":file["path"]}),
        );
        self.fetch(Task::Blob, "pullRequests.diffFileContents", args);
    }
    pub(super) fn pr_diff(&mut self, ui: &mut Ui) {
        if self.fetching(Task::Files) && !self.forge.review.files.is_array() {
            ui.spinner();
            return;
        }
        // Routing restores the saved review. Don't let it replace a new draft mid-edit.
        let editable = self.pr_account_ready();
        let r = &mut self.forge.review;
        if r.changed_head(&self.forge.detail["headSha"]) {
            card(ui, |ui| {
                ui.colored_label(
                    error_color(),
                    tr("The commit changed while you were writing this review. Check the line numbers and content again.", "리뷰 작성 이후 커밋이 바뀌었습니다. 줄 번호와 내용을 다시 확인하세요."),
                );
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new(tr(
                            "I checked the changed lines in the new commit",
                            "새 커밋의 변경 줄 확인 완료",
                        )),
                    )
                    .clicked()
                {
                    r.head = self.forge.detail["headSha"].clone();
                }
            });
        }
        let files = r.files.as_array().map_or(&[][..], Vec::as_slice);
        if files.is_empty() {
            ui.weak(tr("No files changed.", "변경된 파일이 없습니다."));
            return;
        }
        if let Some(path) = r
            .report
            .as_object_mut()
            .and_then(|v| v.remove("chooseFile"))
            && let Some(i) = files.iter().position(|v| v["path"] == path)
        {
            r.file = i;
        }
        let before = r.file;
        let full = r.full;
        ui.horizontal_wrapped(|ui| {
            for (kind, name) in [
                ("code", tr("Code", "코드")),
                ("tests", tr("Tests", "테스트")),
                ("mocks", tr("Mocks", "모의 데이터")),
                ("docs", tr("Docs", "문서")),
                ("generated", tr("Generated", "생성")),
            ] {
                let totals = &r.breakdown[kind];
                if totals["additions"].as_u64().unwrap_or(0)
                    + totals["deletions"].as_u64().unwrap_or(0)
                    > 0
                {
                    ui.weak(format!(
                        "{name}  +{} −{}",
                        totals["additions"], totals["deletions"]
                    ));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 275.).clamp(138., 470.);
            egui::ComboBox::from_id_salt("pr-file")
                .width(width)
                .truncate()
                .selected_text(format!(
                    "{} / {}    {}",
                    r.file + 1,
                    files.len(),
                    s(&files[r.file], "path")
                ))
                .show_ui(ui, |ui| {
                    for (i, item) in files.iter().enumerate() {
                        let viewed = rows(&r.viewed, "files")
                            .iter()
                            .any(|v| v["path"] == item["path"] && v["state"] == "viewed");
                        ui.selectable_value(
                            &mut r.file,
                            i,
                            format!(
                                "{}{}   +{} −{}",
                                if viewed { "✓  " } else { "" },
                                s(item, "path"),
                                item["additions"],
                                item["deletions"]
                            ),
                        );
                    }
                });
            if button(ui, Icon::Back, "", false).clicked() {
                r.file = (r.file + files.len() - 1) % files.len();
            }
            if button(ui, Icon::Arrow, "", false).clicked() {
                r.file = (r.file + 1) % files.len();
            }
            ui.selectable_value(&mut r.full, false, tr("Changes", "변경 줄"));
            ui.selectable_value(&mut r.full, true, tr("Full file", "전체 파일"));
            if r.full {
                ui.checkbox(&mut r.side_by_side, tr("Side by side", "나란히"));
            }
        });
        let file = files[r.file].clone();
        let path = s(&file, "path");
        let status = rows(&r.viewed, "files")
            .iter()
            .find(|v| v["path"] == file["path"]);
        let mut viewed = status.is_some_and(|v| v["state"] == "viewed");
        let load = r.full && (before != r.file || !full);
        if load {
            self.load_diff_blob();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut viewed, tr("Viewed", "검토함")).changed() {
                self.mutate_forge(
                    "pullRequests.setFilesViewed",
                    json!({"files":[{"path":path,"viewed":viewed}]}),
                );
            }
            if ui.small_button(tr("Copy path", "경로 복사")).clicked() {
                ui.ctx().copy_text(path.into());
            }
            ui.colored_label(success(), format!("+{}", file["additions"]));
            ui.colored_label(error_color(), format!("−{}", file["deletions"]));
            if !editable {
                ui.weak(
                    if self.fetching(Task::Identity) || self.fetching(Task::Detail) {
                        tr(
                            "Verifying your account before you can edit this review…",
                            "리뷰 작성 전 계정을 확인하고 있습니다…",
                        )
                    } else {
                        tr(
                            "Refresh to verify your account and edit this review.",
                            "리뷰를 작성하려면 새로고침하여 계정을 확인하세요.",
                        )
                    },
                );
            } else if !self.forge.review.full
                && self.forge.detail["capabilities"]["review"]["inlineComment"] == true
            {
                ui.weak(tr("Select a line to comment", "줄을 선택해 리뷰 작성"));
            }
        });
        let review_open = editable && self.forge.review.report["visible"] == true;
        let max = (ui.available_height() - 48.).max(100.);
        ScrollArea::vertical()
            .id_salt((
                "pr-content",
                self.forge.epoch,
                self.forge.review.file,
                self.forge.review.full,
                review_open,
            ))
            .max_height(max)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if review_open {
                    self.review_form(ui);
                } else {
                    if self.forge.review.full {
                        self.full_file(ui);
                    } else {
                        self.patch(ui, &file, editable);
                    }
                    if editable && self.forge.review.inline["path"] == path {
                        self.inline_editor(ui);
                    }
                    let activity = self.forge.review.activity.clone();
                    for thread in rows(&activity, "reviewThreads")
                        .iter()
                        .filter(|t| t["path"] == path)
                    {
                        self.discussion(ui, thread);
                    }
                }
            });
        ui.separator();
        let r = &mut self.forge.review;
        ui.horizontal_wrapped(|ui| {
            if !editable {
                ui.disable();
            }
            if button(
                ui,
                if review_open { Icon::Back } else { Icon::Check },
                if review_open {
                    tr("Back to file", "파일로 돌아가기")
                } else {
                    tr("Write review", "리뷰 작성")
                },
                review_open,
            )
            .clicked()
            {
                r.report["visible"] = json!(!review_open);
            }
            if !r.drafts.is_empty() {
                ui.weak(message!(
                    "Pending comments: {}",
                    "제출 전 댓글 {}개",
                    r.drafts.len()
                ));
            }
        });
    }
    fn full_file(&mut self, ui: &mut Ui) {
        if self.fetching(Task::Blob) {
            ui.spinner();
            return;
        }
        let r = &self.forge.review;
        if r.blob.is_null() {
            if ui.button(tr("Reload file", "파일 다시 읽기")).clicked() {
                self.load_diff_blob();
            }
            return;
        }
        let render = |ui: &mut Ui, heading: &str, field: &str| {
            caption(ui, heading);
            let source = s(&r.blob, field);
            if source.is_empty() {
                ui.weak(tr("Empty file", "빈 파일"));
                return;
            }
            let end = source.floor_char_boundary(source.len().min(320 * 1024));
            ui.push_id(field, |ui| markdown::code(ui, "", &source[..end]));
            if end < source.len() {
                ui.weak(tr(
                    "Showing the beginning of this large file.",
                    "큰 파일의 앞부분을 표시합니다.",
                ));
            }
        };
        if r.side_by_side && ui.available_width() > 645. {
            ui.columns(2, |cols| {
                render(&mut cols[0], tr("Before", "이전"), "oldContents");
                render(&mut cols[1], tr("After", "이후"), "newContents");
            });
        } else {
            render(ui, tr("Before", "이전"), "oldContents");
            render(ui, tr("After", "이후"), "newContents");
        }
    }
    fn patch(&mut self, ui: &mut Ui, file: &Value, editable: bool) {
        let patch = s(file, "patch");
        if patch.is_empty() {
            ui.weak(tr(
                "No line-by-line diff is available. Check the full file.",
                "줄별 변경 내용이 제공되지 않습니다. 전체 파일을 확인하세요.",
            ));
            return;
        }
        let enabled =
            editable && self.forge.detail["capabilities"]["review"]["inlineComment"] == true;
        let mut selected = None;
        let width = ui.available_width();
        ScrollArea::horizontal()
            .id_salt(("pr-patch", self.forge.review.file))
            .show(ui, |ui| {
                let mut lines = Lines::default();
                ui.spacing_mut().item_spacing.y = 0.;
                for (i, line) in patch.lines().take(6000).enumerate() {
                    let pos = lines.position(line);
                    let tint = match line.as_bytes().first() {
                        Some(b'+') => success(),
                        Some(b'-') => error_color(),
                        Some(b'@') => accent(),
                        _ => text_color(),
                    };
                    let num = |k: &str| {
                        pos.as_ref()
                            .and_then(|v| v[k].as_u64())
                            .map(|x| x.to_string())
                            .unwrap_or_default()
                    };
                    let pending =
                        self.forge.review.drafts.iter().any(|v| {
                            v["path"] == file["path"] && Some(&v["position"]) == pos.as_ref()
                        });
                    let highlighted = self.forge.review.inline["path"] == file["path"]
                        && Some(&self.forge.review.inline["position"]) == pos.as_ref();
                    let preview = &line[..line.floor_char_boundary(line.len().min(8192))];
                    let text = format!(
                        "{:>4} {:>4} {}  {preview}",
                        num("oldLine"),
                        num("newLine"),
                        if pending { "●" } else { " " }
                    );
                    let galley =
                        ui.painter()
                            .layout_no_wrap(text, egui::FontId::monospace(13.), tint);
                    let size = vec2(
                        width.max(galley.size().x + 16.),
                        (galley.size().y + 6.).max(22.),
                    );
                    let clickable = enabled && pos.is_some();
                    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    let response = ui.interact(
                        rect,
                        ui.make_persistent_id(("patch", i)),
                        if clickable {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        },
                    );
                    let fill = if highlighted || pending || clickable && response.hovered() {
                        pale()
                    } else if tint == text_color() {
                        surface()
                    } else {
                        tint.gamma_multiply(0.09)
                    };
                    ui.painter().rect_filled(rect, 0., fill);
                    ui.painter().galley(rect.min + vec2(7., 3.), galley, tint);
                    if clickable && response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if clickable
                        && response.clicked()
                        && let Some(p) = pos
                    {
                        selected = Some(p);
                    }
                }
            });
        if patch.lines().count() > 6000 {
            ui.weak(tr(
                "Showing only the first 6,000 lines.",
                "6,000줄까지만 표시했습니다.",
            ));
        }
        if let Some(pos) = selected {
            let mut note = json!({"path":file["path"],"position":pos,"body":""});
            if file["previousPath"] != file["path"] {
                note["oldPath"] = file["previousPath"].clone();
            }
            let active = &self.forge.review.inline;
            if active["path"] == file["path"] {
                note["body"] = active["body"].clone();
                if ui.input(|i| i.modifiers.shift)
                    && self.forge.detail["capabilities"]["review"]["rangeComment"] == true
                {
                    note["startPosition"] = active["position"].clone();
                }
            }
            self.forge.review.inline = note;
            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
        }
    }
    fn inline_editor(&mut self, ui: &mut Ui) {
        let r = &mut self.forge.review;
        card(ui, |ui| {
            let item = &mut r.inline;
            let pos = &item["position"];
            let start = if item["startPosition"].is_object() {
                format!("{} ~ ", position_label(&item["startPosition"]))
            } else {
                String::new()
            };
            ui.horizontal_wrapped(|ui| {
                ui.code(format!(
                    "{}    {start}{}",
                    s(item, "path"),
                    position_label(pos)
                ));
                ui.weak(tr(
                    "Shift-click to select a range",
                    "Shift + 클릭으로 범위 지정",
                ));
            });
            if item["position"]["kind"] == "context" {
                ui.horizontal(|ui| {
                    for (side, name) in [
                        ("left", tr("Old line", "이전 줄")),
                        ("right", tr("New line", "변경 후 줄")),
                    ] {
                        if ui
                            .selectable_label(item["position"]["side"] == side, name)
                            .clicked()
                        {
                            item["position"]["side"] = json!(side);
                        }
                    }
                });
            }
            multiline(
                ui,
                item,
                "body",
                tr("Comment on this line", "줄에 대한 의견"),
                3,
            );
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !s(item, "body").trim().is_empty(),
                        egui::Button::new(tr("Add to review", "리뷰에 추가")),
                    )
                    .clicked()
                {
                    r.drafts.push(item.take());
                    r.report["visible"] = json!(true);
                }
                if ui.button(tr("Cancel", "취소")).clicked() {
                    *item = Value::Null;
                }
            });
        });
    }
    fn review_form(&mut self, ui: &mut Ui) {
        let r = &mut self.forge.review;
        let mut remove = None;
        for (i, v) in r.drafts.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.code(format!(
                            "{}  {}",
                            s(v, "path"),
                            position_label(&v["position"])
                        ));
                        if ui.small_button(tr("Delete", "삭제")).clicked() {
                            remove = Some(i);
                        }
                    });
                    multiline(ui, v, "body", tr("Code review", "코드 리뷰"), 2);
                })
            });
        }
        if let Some(i) = remove {
            r.drafts.remove(i);
        }
        if !r.report["verdict"].is_string() {
            r.report["verdict"] = json!("comment");
        }
        ui.horizontal_wrapped(|ui| {
            for verdict in rows(&self.forge.detail["viewerPermissions"], "verdicts")
                .iter()
                .filter_map(Value::as_str)
            {
                let label = match verdict {
                    "approve" => tr("Approve", "승인"),
                    "request-changes" => tr("Request changes", "수정 요청"),
                    _ => tr("Comment", "의견"),
                };
                if ui
                    .selectable_label(r.report["verdict"] == verdict, label)
                    .clicked()
                {
                    r.report["verdict"] = json!(verdict);
                }
            }
        });
        multiline(
            ui,
            &mut r.report,
            "body",
            tr("Review summary", "전체 리뷰 의견"),
            5,
        );
        let valid = !s(&r.report, "body").trim().is_empty()
            || r.report["verdict"] == "approve"
            || r.report["verdict"] == "comment" && !r.drafts.is_empty();
        if ui
            .add_enabled(
                valid
                    && r.head == self.forge.detail["headSha"]
                    && !rows(&self.forge.detail["viewerPermissions"], "verdicts").is_empty(),
                egui::Button::new(tr("Review before submitting", "리뷰 제출 검토")),
            )
            .clicked()
        {
            let mut args = json!({"comments":r.drafts,"body":s(&r.report,"body"),"verdict":r.report["verdict"]});
            if let Some(head) = r.head.as_str() {
                args["expectedHeadSha"] = json!(head);
            }
            let message = Question::Submit {
                repo: s(&self.forge.detail, "repository").to_owned(),
                number: self.forge.detail["number"].to_string(),
                comments: r.drafts.len(),
            };
            self.propose_forge("pullRequests.submitReview", args, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hunk_positions_track_both_versions() {
        let mut counter = Lines::default();
        assert!(counter.position("--- a.txt").is_none());
        counter.position("@@ -8,3 +4,2 @@ main");
        assert_eq!(counter.position("-deleted").unwrap()["oldLine"], 8);
        assert_eq!(counter.position("+added").unwrap()["newLine"], 4);
        assert_eq!(
            counter.position(" context").unwrap(),
            json!({"kind":"context","side":"right","oldLine":9,"newLine":5})
        );
        assert_eq!(hunk("@@ -0,0 +1 @@"), Some((0, 1)));
    }
}
