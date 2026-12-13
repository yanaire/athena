//! A proposed plan is text, not a request to change interaction mode or send.
//! Re-resolve the one eligible row when applying; never park its body in UI state.
use super::*;
use egui::{Context, Event, Id, Key, PointerButton};

struct Plan<'a> {
    id: &'a str,
    stamp: Id,
    body: &'a str,
}

fn field<'a>(row: &'a Value, k: &str) -> Option<&'a str> {
    row[k].as_str().filter(|s| !s.is_empty() && s.trim() == *s)
}

// This server calls a proposed plan "draft" even after a completed run.
// A pending stream, an older revision, or two competing plans are not choices.
fn latest<'a>(detail: &'a Value, row: &Value, provider: &str, visit: Id) -> Option<Plan<'a>> {
    let thread = field(row, "id")?;
    let run_id = field(row, "latestRunId")?;
    let runs = rows(detail, "runs");
    let run = runs.last()?;
    if row["hasActionableProposedPlan"] != true
        || !row["activeRunId"].is_null()
        || row["status"] != "completed"
        || run["id"] != run_id
        || run["status"] != "completed"
        || run["threadId"] != thread
        || run["providerInstanceId"] != provider
        || runs.iter().any(|r| r["completedAt"].is_null())
        || runs.iter().filter(|r| r["id"] == run_id).count() != 1
    {
        return None;
    }
    let mut plans = rows(detail, "plans")
        .iter()
        .filter(|p| p["runId"] == run_id && p["kind"] == "proposed_plan" && p["status"] == "draft");
    let plan = plans.next()?;
    let plan_id = field(plan, "id")?;
    if plans.next().is_some()
        || plan["threadId"] != thread
        || rows(detail, "plans")
            .iter()
            .filter(|p| p["id"] == plan_id)
            .count()
            != 1
    {
        return None;
    }
    let items = rows(detail, "turnItems");
    let mut matching = items
        .iter()
        .filter(|it| it["planId"] == plan_id && it["type"] == "proposed_plan");
    let item = matching.next()?;
    let id = field(item, "id")?;
    let body = item["markdown"].as_str()?;
    if matching.next().is_some() || items.iter().filter(|v|v["id"]==id).count()!=1
        || item["threadId"]!=thread || item["runId"]!=run_id || item["streaming"]!=false
        || item["status"]!="completed" || item["truncated"]==true || item["detailOmitted"]==true
        || plan["markdown"]!=body || body.trim().is_empty()
        // Don't arm a /side or /fork command for the next ordinary Enter.
        || body.trim_start().starts_with('/')
        // worker/activity caps streamed text at the last UTF-8 boundary before 512 KiB.
        || body.len()>=512*1024-3
        || body.ends_with("\n… output truncated for transport")
    {
        return None;
    }
    let stamp = visit.with((
        id,
        run_id,
        plan_id,
        field(item, "updatedAt")?,
        field(item, "completedAt")?,
        field(run, "completedAt")?,
        body,
    ));
    Some(Plan { id, stamp, body })
}

fn current<'a>(app: &'a App, ctx: &Context) -> Option<Plan<'a>> {
    if !app.draft.text.is_empty() || !app.draft.attachments.is_empty()
        || app.queue.has_local_input() || app.pending_sync || app.commands.scroll_to.is_some()
        || app.commands.send_new.is_some() || app.commands.after_send.is_some() || app.commands.advance.is_some()
        || app.outputs_sheet_layout(ctx)|| egui::Popup::is_any_open(ctx)
        || ctx.memory(|m|m.top_modal_layer().is_some())
        || [Job::Open,Job::Focus,Job::Shell,Job::Thread,Job::UpdateProject,Job::Side,Job::Fork].into_iter().any(|j|app.jobs.busy(j))
        // Reuse the current provider, checkout, policy, prompt, IME, upload
        // and visit checks. Don't use an alternative mode as a grant.
        || !app.can_choose_permission(&app.runtime)
    {
        return None;
    }
    let t = app.command_target()?;
    let thread = &t.detail["thread"];
    let mode = if app.plan { "plan" } else { "default" };
    if thread["interactionMode"] != mode
        || t.row["interactionMode"] != mode
        || t.row["updatedAt"] != thread["updatedAt"]
        || !t.row["pendingRuntimeRequest"].is_null()
    {
        return None;
    }
    let owner = Id::new((
        "plan-draft",
        t.env,
        t.project,
        t.thread,
        t.generation,
        app.jobs.provider_clock(),
        app.jobs.last_issued(),
        (&app.provider, &app.model, &app.runtime, app.plan),
        field(thread, "updatedAt")?,
        ctx.viewport_id(),
        crate::locale::is_ko(),
    ));
    latest(t.detail, t.row, &app.provider, owner)
}

#[derive(Clone, Copy)]
struct Prior {
    pass: u64,
    stamp: Id,
    bounds: egui::Rect,
    held: Option<Id>,
    focused: bool,
}

pub(super) fn button(app: &App, ui: &mut Ui, item: &Value) -> Option<Id> {
    let target = rows(&app.detail, "runs")
        .last()
        .filter(|r| r["id"] == item["runId"])
        .and_then(|_| current(app, ui.ctx()))
        .filter(|p| item["id"] == p.id && item["markdown"] == p.body)
        .map(|p| p.stamp);
    let r = ui
        .push_id(("plan-insert", target), |ui| {
            ui.add_enabled(
                target.is_some(),
                egui::Button::new(tr("Insert plan into draft", "계획을 작성창에 넣기")),
            )
            .on_hover_text(tr(
                "Insert the plan text without sending or changing modes.",
                "모드 변경이나 전송 없이 계획 원문만 넣습니다.",
            ))
            .on_disabled_hover_text(tr(
                "Use an empty draft and the latest completed plan when the conversation is ready.",
                "대화가 준비되면 빈 작성창에 최신 완료 계획을 넣을 수 있습니다.",
            ))
        })
        .inner;
    accepted(ui, r, target?, "plan-visit")
}

// Exports use the original plan, never its rendered title, folded preview,
// or any generated instruction. ECMAScript trimEnd also trims FEFF but
// excludes the next-line control U+0085.
fn export(source: &str) -> String {
    let body =
        source.trim_end_matches(|c: char| c == '\u{feff}' || c != '\u{85}' && c.is_whitespace());
    format!("{body}\n")
}

pub(super) fn card_owner(app: &App, item: &Value) -> Option<Id> {
    let thread = &app.detail["thread"];
    let env = field(&app.config["environment"], "environmentId")?;
    let key = field(item, "id")?;
    let body = item["markdown"].as_str()?;
    if item["type"] != "proposed_plan"
        || item["status"] != "completed"
        || item["streaming"] != false
        || item["threadId"] != app.thread
        || thread["id"] != app.thread
        || thread["projectId"] != app.project
        || app.thread.is_empty()
        || app.project.is_empty()
        || item.get("environmentId").is_some_and(|id| id != env)
        || thread.get("environmentId").is_some_and(|id| id != env)
        || item["truncated"] == true
        || item["detailOmitted"] == true
        || body.trim().is_empty()
        || rows(&app.detail, "turnItems")
            .iter()
            .filter(|v| v["id"] == key)
            .count()
            != 1
    {
        return None;
    }
    Some(Id::new((
        "plan-visit",
        env,
        &app.project,
        &app.thread,
        app.generation,
        app.jobs.provider_clock(),
        app.archived,
        key,
        field(item, "runId")?,
        field(item, "updatedAt")?,
        body,
    )))
}

pub(super) fn interactive(app: &App, ctx: &Context) -> bool {
    !app.commands.ime_active()
        && !app.commands.palette
        && !app.commands.picker.open()
        && !app.outputs_sheet_layout(ctx)
        && !app.composer_covered()
        && !egui::Popup::is_any_open(ctx)
        && ctx.memory(|m| m.top_modal_layer().is_none())
}

pub(super) fn copy(ui: &mut Ui, item: &Value, target: Option<Id>) {
    let r = ui
        .push_id(("plan-export", target), |ui| {
            ui.add_enabled(
                target.is_some(),
                egui::Button::new(tr("Copy to clipboard", "계획 복사")),
            )
        })
        .inner;
    if let Some(stamp) = target
        && accepted(ui, r, stamp, "plan-copy").is_some()
    {
        ui.ctx().copy_text(export(s(item, "markdown")));
    }
}

// Check both ends of an activation with stable identity, geometry and focus.
fn accepted(ui: &mut Ui, r: egui::Response, stamp: Id, name: &str) -> Option<Id> {
    let pass = ui.ctx().cumulative_pass_nr();
    let slot = ui.id().with(name);
    let prev = ui.data(|d| d.get_temp::<Prior>(slot)).filter(|p| {
        p.pass.checked_add(1) == Some(pass) && p.stamp == stamp && p.bounds == r.interact_rect
    });
    let valid = prev.is_some()
        && r.enabled()
        && r.interact_rect.contains(r.rect.center())
        && ui.input(|i| {
            i.focused
                && i.modifiers.is_none()
                && i.raw.dropped_files.is_empty()
                && single(&i.raw.events)
        });
    let focused = r.has_focus();
    let holding = r.is_pointer_button_down_on();
    let directed = if r.clicked_by(PointerButton::Primary) {
        r.interact_pointer_pos()
            .is_some_and(|pt| r.interact_rect.contains(pt))
    } else {
        focused && prev.is_some_and(|p| p.focused)
    };
    let mut next = Prior {
        pass,
        stamp,
        bounds: r.interact_rect,
        held: prev.and_then(|p| p.held),
        focused,
    };
    let clicked = valid && crate::settings::confirmation::clicked(r, &mut next.held);
    if !valid || !holding {
        next.held = None;
    }
    ui.data_mut(|d| d.insert_temp(slot, next));
    (clicked && directed).then(|| stamp.with(pass))
}

fn single(events: &[Event]) -> bool {
    let (mut down, mut up, mut key, mut text) = (false, false, None, false);
    for event in events {
        match event {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed,
                modifiers,
                ..
            } if modifiers.is_none() && !up && (!*pressed || !down) => {
                if *pressed {
                    down = true;
                } else {
                    up = true;
                }
            }
            Event::Key {
                key: k @ (Key::Space | Key::Enter),
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if key.is_none() && modifiers.is_none() => key = Some(*k),
            Event::Text(t) if t == " " && !text => text = true,
            Event::PointerMoved(_) | Event::MouseMoved(_) | Event::Key { pressed: false, .. } => {}
            _ => return false,
        }
    }
    (!text || key == Some(Key::Space)) && (key.is_none() || (!down && !up))
}

impl App {
    pub(in crate::chat) fn draft_plan(&mut self, ctx: &Context, owner: Id) {
        let Some(plan) =
            current(self, ctx).filter(|p| p.stamp.with(ctx.cumulative_pass_nr()) == owner)
        else {
            return;
        };
        let text = plan.body.to_owned();
        insert_suggestion(ctx, composer_id(&self.thread), &mut self.draft.text, text);
        self.commands.recall = Default::default();
        self.focus = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_preserves_the_title_and_summary_and_ends_in_one_line_feed() {
        let text = "  # 작업\r\n\r\n## Summary\n✅";
        for suffix in ["", "\r\n \t\n", "\u{feff}", "\u{2028}\u{3000}"] {
            assert_eq!(export(&format!("{text}{suffix}")), format!("{text}\n"));
        }
        assert_eq!(export("x\u{85}  "), "x\u{85}\n");
    }
    #[test]
    fn only_the_unambiguous_completed_plan_round_trips_verbatim() {
        let body = "  # 확인\n\n한글🙂   \n";
        let row = json!({"id":"t","latestRunId":"r","status":"completed","hasActionableProposedPlan":true});
        let detail = json!({"runs":[{"id":"r","threadId":"t","completedAt":"2","status":"completed","providerInstanceId":"local"}],
        "turnItems":[{"id":"a","planId":"a","threadId":"t","type":"proposed_plan","status":"completed","streaming":false,"markdown":body,"runId":"r","updatedAt":"1","completedAt":"1"}],
        "plans":[{"id":"a","threadId":"t","kind":"proposed_plan","status":"draft","markdown":body,"runId":"r"}]});
        let visit = Id::new(1);
        let a = latest(&detail, &row, "local", visit).unwrap();
        assert_eq!(a.body, body);
        assert_ne!(
            a.stamp,
            latest(&detail, &row, "local", Id::new(2)).unwrap().stamp
        );
        assert!(latest(&detail, &row, "other", visit).is_none());
        for (path, value) in [
            ("/turnItems/0/streaming", json!(true)),
            ("/turnItems/0/status", json!("cancelled")),
            ("/turnItems/0/markdown", json!("other")),
            ("/plans/0/status", json!("superseded")),
            ("/runs/0/status", json!("running")),
            ("/runs/0/threadId", json!("other")),
        ] {
            let mut d = detail.clone();
            *d.pointer_mut(path).unwrap() = value;
            assert!(latest(&d, &row, "local", visit).is_none(), "{path}");
        }
        for key in ["plans", "runs", "turnItems"] {
            let mut d = detail.clone();
            d[key].as_array_mut().unwrap().push(detail[key][0].clone());
            assert!(latest(&d, &row, "local", visit).is_none());
        }
        for t in ["", " \n", "  /side follow-up", "\n/fork"] {
            let mut d = detail.clone();
            d["plans"][0]["markdown"] = json!(t);
            d["turnItems"][0]["markdown"] = json!(t);
            assert!(latest(&d, &row, "local", visit).is_none());
        }
    }
}
