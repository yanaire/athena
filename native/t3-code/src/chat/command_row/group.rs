//! Group only verified successful local commands or completed native tasks.
//! Other tools (including MCP represented as command_execution) stay separate.
mod agents;
use super::{App, Ui, Value, hover_fill, ink, message, muted, rows, s};
use crate::app::ThreadTarget;
use egui::{Event, Id, Key, PointerButton, Rect, Sense, WidgetInfo, WidgetType, vec2};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(in crate::chat) struct Groups {
    groups: VecDeque<Group>,
    anchor: bool,
    blocked: bool,
    agent_lane: Option<Id>,
}

struct Group {
    first: usize,
    key: Id,
    members: Vec<Id>,
    agents: bool,
    reveal: bool,
    hidden: bool,
}

#[derive(Clone, Copy, Default)]
struct State {
    open: bool,
    pass: u64,
    hold: bool,
    pressed: Option<Rect>,
}

fn unique<'a>(records: &'a [Value], field: &str) -> HashMap<&'a str, Option<&'a Value>> {
    let mut index = HashMap::with_capacity(records.len());
    for r in records {
        let key = s(r, field);
        if !key.trim().is_empty() {
            index
                .entry(key)
                .and_modify(|one| *one = None)
                .or_insert(Some(r));
        }
    }
    index
}

fn belongs(target: &ThreadTarget<'_>, row: &Value) -> bool {
    row["threadId"] == target.thread
        && row.get("environmentId").is_none_or(|v| v == target.env)
        && row.get("projectId").is_none_or(|v| v == target.project)
        && row.get("sourceThreadId").is_none_or(|v| v == target.thread)
}

fn finished(row: &Value) -> bool {
    row["status"] == "completed" && !s(row, "completedAt").trim().is_empty()
}

// Projection::item does not set attemptId, and providerTurnId can be null.
// One completed attempt on the same root, not an inferred or current session.
fn eligible_runs<'a>(target: &ThreadTarget<'a>) -> HashMap<&'a str, &'a Value> {
    let detail = target.detail;
    let attempts = rows(detail, "attempts");
    let by_run = unique(attempts, "runId");
    let by_id = unique(attempts, "id");
    let sessions = unique(rows(detail, "providerSessions"), "id");
    let roots = unique(rows(detail, "nodes"), "id");
    unique(rows(detail, "runs"), "id")
        .into_iter()
        .filter_map(|(id, run)| {
            let run = run?;
            let attempt = (*by_run.get(id)?)?;
            let key = s(run, "activeAttemptId");
            let session = (*sessions.get(key)?)?;
            let node = (*roots.get(s(run, "rootNodeId"))?)?;
            (belongs(target, run)
                && finished(run)
                && attempt["id"] == key
                && by_id.get(key)?.is_some()
                && finished(attempt)
                && belongs(target, node)
                && node["runId"] == id
                && finished(node)
                && node["kind"] == "root_turn"
                && node["rootNodeId"] == node["id"]
                && node["parentNodeId"].is_null()
                && node["runtimeRequestId"].is_null()
                && !s(node, "providerTurnId").trim().is_empty()
                && node["providerTurnId"] == attempt["providerTurnId"]
                && node["providerThreadId"] == run["providerThreadId"]
                && attempt["rootNodeId"] == node["id"]
                && !s(run, "providerThreadId").trim().is_empty()
                && attempt["providerThreadId"] == run["providerThreadId"]
                && !s(run, "providerInstanceId").trim().is_empty()
                && [session, attempt].iter().all(|v| {
                    v.get("threadId").is_none_or(|t| t == target.thread)
                        && v.get("projectId").is_none_or(|p| p == target.project)
                        && v.get("environmentId").is_none_or(|e| e == target.env)
                })
                && session["providerInstanceId"] == run["providerInstanceId"]
                && attempt["providerInstanceId"] == run["providerInstanceId"]
                && session["driver"] == "codex"
                && session["status"] == "stopped")
                .then_some((id, run))
        })
        .collect()
}

// Codex stores a character-limited excerpt even when there is no explicit
// truncation marker. Never automatically hide a possibly incomplete result.
fn below_excerpt_limit(output: &str) -> bool {
    const LIMIT: usize = 64 * 1024;
    output.len() < LIMIT || output.chars().nth(LIMIT - 1).is_none()
}

fn successful(item: &Value) -> bool {
    item["type"] == "command_execution"
        && item["exitCode"].as_i64() == Some(0)
        && finished(item)
        && !s(item, "input").trim().is_empty()
        && !s(item, "updatedAt").trim().is_empty()
        && item["parentItemId"].is_null()
        && item["backgroundTaskId"].is_null()
        && item["toolNonExecutionKind"].is_null()
        && item["failure"].is_null()
        && (item["output"].is_null() || item["output"].is_string())
        && below_excerpt_limit(s(item, "output"))
        && !s(item, "output").ends_with("\n… output truncated for transport")
        && [
            "outputIndicatesFailure",
            "streaming",
            "truncated",
            "outputOmitted",
            "detailOmitted",
        ]
        .iter()
        .all(|k| item.get(*k).is_none_or(|v| v == false))
}

fn collect(target: &ThreadTarget<'_>, owner: Id, jump: Option<&str>) -> VecDeque<Group> {
    let items = rows(target.detail, "turnItems");
    let agents = agents::Index::new(target, owner, jump);
    if agents.is_none() && !items.windows(2).any(|pair| pair.iter().all(successful)) {
        return VecDeque::new();
    }
    let runs = eligible_runs(target);
    let ids = unique(items, "id");
    let mut sets = VecDeque::new();
    let mut start = 0;
    while start < items.len() {
        let first = &items[start];
        if first["type"] == "subagent"
            && let Some(index) = &agents
        {
            // Never collapse the successful half of a mixed subagent run.
            let count = items[start..]
                .iter()
                .take_while(|item| item["type"] == "subagent")
                .count();
            if let Some(run) = runs.get(s(first, "runId"))
                && let Some(group) = index.group(run, start, &items[start..start + count], &ids)
            {
                sets.push_back(group);
            }
            start += count;
            continue;
        }
        if !successful(first) {
            start += 1;
            continue;
        }
        let Some(&run) = runs.get(s(first, "runId")) else {
            start += 1;
            continue;
        };
        let mut key = owner.with((
            s(run, "id"),
            s(run, "activeAttemptId"),
            s(run, "providerInstanceId"),
        ));
        let mut reveal = false;
        let mut members = vec![];
        for item in &items[start..] {
            let id = s(item, "id");
            if item["runId"] != run["id"]
                || item["nodeId"] != run["rootNodeId"]
                || item["providerThreadId"] != run["providerThreadId"]
                || item
                    .get("providerInstanceId")
                    .is_some_and(|p| p != &run["providerInstanceId"])
                || !item["providerTurnId"].is_null()
                || ["attemptId", "runAttemptId"]
                    .iter()
                    .any(|field| !item[*field].is_null() && item[*field] != run["activeAttemptId"])
                || !belongs(target, item)
                || !successful(item)
                || !matches!(ids.get(id), Some(Some(_)))
            {
                break;
            }
            reveal |= jump == Some(id);
            members.push(Id::new(id));
            key = key.with((id, s(item, "updatedAt"), s(item, "completedAt")));
        }
        let count = members.len();
        if count >= 2 {
            sets.push_back(Group {
                first: start,
                key,
                members,
                agents: false,
                reveal,
                hidden: false,
            });
        }
        start += count.max(1);
    }
    sets
}

impl Groups {
    pub(in crate::chat) fn prepare(app: &App, ui: &Ui, blocked: bool) -> Self {
        // A non-groupable pass can still expose an individual disclosure.
        let viewer = Self {
            agent_lane: Some(agents::lane(
                s(&app.config["environment"], "environmentId"),
                &app.project,
                &app.thread,
                &app.detail["thread"],
            )),
            ..Self::default()
        };
        let Some(target) = app.command_target() else {
            return viewer;
        };
        let Some(project) = app.settings.ready_checkout(&target) else {
            return viewer;
        };
        if !app.settings.prefs.show_tools
            || app.provider.trim().is_empty()
            || [target.row, &target.detail["thread"]].iter().any(|t| {
                !t["guestShare"].is_null()
                    || !t["handoff"].is_null()
                    || t["providerInstanceId"] != app.provider
            })
        {
            return viewer;
        }
        let owner = ui.id().with((
            "command-group",
            ui.ctx().viewport_id(),
            target.env,
            target.project,
            target.thread,
            target.generation,
            app.jobs.provider_clock(),
            &app.provider,
            s(project, "workspaceRoot"),
            s(target.row, "worktreePath"),
        ));
        let groups = collect(&target, owner, app.commands.scroll_to.as_deref());
        let pass = ui.ctx().cumulative_pass_nr();
        let anchor = groups.iter().any(|g| {
            g.reveal
                || ui
                    .data(|d| d.get_temp::<State>(g.key))
                    .is_some_and(|s| s.hold && s.pass.checked_add(1) == Some(pass))
        });
        Self {
            groups,
            anchor,
            blocked,
            ..viewer
        }
    }

    pub(in crate::chat) fn anchor(&self) -> bool {
        self.anchor
    }

    pub(in crate::chat) fn hidden(&mut self, ui: &mut Ui, slot: usize) -> bool {
        let Some(group) = self.groups.front_mut() else {
            return false;
        };
        if slot < group.first {
            return false;
        }
        if slot == group.first {
            group.hidden = group.header(ui, self.blocked);
        }
        let skip = group.hidden;
        if slot + 1 == group.first + group.members.len() {
            self.groups.pop_front();
        }
        // The original push_id scope consumes exactly one parent auto-ID.
        if skip {
            ui.skip_ahead_auto_ids(1);
        }
        skip
    }
}

impl Group {
    fn child_active(&self, ui: &Ui) -> bool {
        // egui 0.33: push_id(item) -> CollapsingHeader's vertical scope
        // -> id_salt(item). A regression test pins this chain to the
        // real header: never fold a child already open or keyboard-focused.
        self.members.iter().any(|salt| {
            let id = ui.id().with(salt).with(Id::from("child")).with(salt);
            ui.ctx().read_response(id).is_some_and(|r| {
                r.has_focus()
                    || r.is_pointer_button_down_on()
                    || egui::collapsing_header::CollapsingState::load(ui.ctx(), id)
                        .is_some_and(|s| s.is_open())
            })
        })
    }

    fn header(&self, ui: &mut Ui, blocked: bool) -> bool {
        let n = self.members.len();
        let label = if self.agents {
            message!("{n} subagents · {n} done", "하위 작업 {n}개 · 완료 {n}개")
        } else {
            message!("Ran {n} commands", "명령 {n}개 실행함")
        };
        let galley = ui.painter().layout_no_wrap(
            label.clone(),
            egui::FontSelection::Default.resolve(ui.style()),
            muted(),
        );
        let size = vec2(galley.size().x + 32., (galley.size().y + 6.).max(24.));
        if size.x > ui.available_width() {
            return false;
        }
        let rect = Rect::from_min_size(ui.available_rect_before_wrap().min, size);
        let pass = ui.ctx().cumulative_pass_nr();
        let prior = ui.data(|d| d.get_temp::<State>(self.key));
        let continuous = prior.is_some_and(|p| p.pass.checked_add(1) == Some(pass));
        let mut open = self.reveal || prior.is_some_and(|s| s.open);
        if !continuous {
            if self.agents {
                let Some(keep_open) = agents::enter(ui, &self.members, blocked) else {
                    return false;
                };
                open |= keep_open;
            } else {
                open |= self.child_active(ui);
            }
        }
        ui.add_space(size.y + ui.spacing().item_spacing.y);
        let enabled = !blocked
            && ui.is_enabled()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none())
            && ui.input(|i| i.focused);
        let r = ui.interact(
            rect,
            self.key,
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        r.widget_info(|| WidgetInfo::selected(WidgetType::CollapsingHeader, enabled, open, &label));
        let mut state = State {
            open,
            pass,
            ..Default::default()
        };
        if enabled && continuous && ui.clip_rect().contains(rect.center()) {
            let prior = prior.unwrap();
            state.pressed = press(ui, &r, prior.pressed);
            if r.clicked() && activation(ui, &r, prior.pressed) {
                // Grow on the next pass, with bottom-follow paused. The
                // activating event can never also activate a revealed row.
                state.open = !open;
                state.hold = true;
                ui.ctx().request_repaint();
            }
        } else if !enabled && r.has_focus() {
            r.surrender_focus();
        }
        ui.data_mut(|d| d.insert_temp(self.key, state));
        if ui.is_rect_visible(rect) {
            let hot = enabled && (r.hovered() || r.has_focus());
            let p = ui.painter();
            if hot {
                p.rect_filled(rect, 5., hover_fill());
            }
            let color = if hot { ink() } else { muted() };
            let at = rect.left_center() + vec2(12., 0.);
            let points = if open {
                [(-4., -2.), (0., 2.), (4., -2.)]
            } else {
                [(-2., -4.), (2., 0.), (-2., 4.)]
            };
            p.line(
                points.map(|(x, y)| at + vec2(x, y)).to_vec(),
                egui::Stroke::new(1.5_f32, color),
            );
            p.galley_with_override_text_color(
                rect.left_center() + vec2(24., -galley.size().y / 2.),
                galley,
                color,
            );
            if enabled {
                r.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
        !open
    }
}

fn press(ui: &Ui, r: &egui::Response, prior: Option<Rect>) -> Option<Rect> {
    if !r.is_pointer_button_down_on() {
        return None;
    }
    ui.input(|i| {
        let down = i.pointer.button_pressed(PointerButton::Primary);
        let clean = i.modifiers.is_none()
            && i.raw.events.iter().all(|event| match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers,
                    pos,
                } => modifiers.is_none() && r.rect.contains(*pos),
                Event::PointerMoved(_) | Event::MouseMoved(_) => true,
                _ => false,
            });
        (clean && (down || prior == Some(r.rect))).then_some(r.rect)
    })
}

fn activation(ui: &Ui, r: &egui::Response, prior: Option<Rect>) -> bool {
    if !super::super::copy_button::single_action(ui) {
        return false;
    }
    // Response queries acquire the Context lock; do not nest them inside input().
    let pointer = r.clicked_by(PointerButton::Primary);
    let keyboard = r.has_focus() && !r.gained_focus();
    ui.input(|i| {
        let mut space = false;
        let mut text = false;
        if !i.modifiers.is_none()
            || !i.raw.events.iter().all(|event| match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    space = *key == Key::Space;
                    modifiers.is_none()
                }
                Event::PointerButton { modifiers, pos, .. } => {
                    modifiers.is_none() && r.rect.contains(*pos)
                }
                Event::Text(t) if !text => {
                    text = true;
                    t == " "
                }
                Event::Text(_) => false,
                _ => true,
            })
        {
            return false;
        }
        if pointer {
            !text
                && (prior == Some(r.rect) || i.pointer.button_pressed(PointerButton::Primary))
                && i.pointer.button_released(PointerButton::Primary)
        } else {
            keyboard && (!text || space)
        }
    })
}

#[cfg(test)]
mod tests;
