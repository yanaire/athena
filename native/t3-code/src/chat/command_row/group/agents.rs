//! A Codex receiver can finish independently of the parent. Fold only
//! complete, adjacent, local records, never a stop, link or workflow control.
use super::{Group, Groups, Id, ThreadTarget, Ui, Value, belongs, finished, rows, s, unique};
use std::collections::{HashMap, HashSet};

type Table<'a> = HashMap<&'a str, Option<&'a Value>>;

pub(super) struct Index<'a> {
    target: &'a ThreadTarget<'a>,
    tasks: Table<'a>,
    references: Table<'a>,
    attempts: Table<'a>,
    owner: Id,
    jump: Option<&'a str>,
}

impl<'a> Index<'a> {
    pub(super) fn new(
        target: &'a ThreadTarget<'a>,
        owner: Id,
        jump: Option<&'a str>,
    ) -> Option<Self> {
        let items = rows(target.detail, "turnItems");
        if !items
            .windows(2)
            .any(|pair| pair.iter().all(|r| r["type"] == "subagent"))
        {
            return None;
        }
        Some(Self {
            target,
            tasks: unique(rows(target.detail, "subagents"), "id"),
            references: unique(items, "subagentId"),
            attempts: unique(rows(target.detail, "attempts"), "runId"),
            owner,
            jump,
        })
    }

    pub(super) fn group(
        &self,
        run: &Value,
        first: usize,
        items: &[Value],
        ids: &Table<'_>,
    ) -> Option<Group> {
        let thread = &self.target.detail["thread"];
        let attempt = (*self.attempts.get(s(run, "id"))?)?;
        if !(2..=128).contains(&items.len())
            || thread["providerInstanceId"] != run["providerInstanceId"]
            || thread["activeProviderThreadId"] != run["providerThreadId"]
            || attempt["reason"] != "initial"
            || attempt["attemptOrdinal"] != 1
            || !run["contextHandoffId"].is_null()
            || self
                .target
                .row
                .get("activeProviderThreadId")
                .is_some_and(|v| v != &run["providerThreadId"])
        {
            return None;
        }
        let lane = lane(
            self.target.env,
            self.target.project,
            self.target.thread,
            thread,
        );
        let mut key = self.owner.with((
            "agent-group",
            s(run, "id"),
            s(attempt, "id"),
            s(run, "providerThreadId"),
        ));
        let mut members = Vec::with_capacity(items.len());
        let mut natives = HashSet::new();
        let mut reveal = false;
        let ordinal = items.first()?["ordinal"].as_u64()?;
        let base = run["ordinal"].as_u64()?.checked_mul(1_000_000)?;
        if base == 0
            || ordinal <= base
            || ordinal.checked_add(items.len() as u64)? > base.checked_add(1_000_000)?
        {
            return None;
        }
        for (ordinal, item) in (ordinal..).zip(items) {
            let id = s(item, "id");
            let child = s(item, "subagentId");
            let task = (*self.tasks.get(child)?)?;
            let native = &task["nativeTaskRef"];
            let name = s(native, "nativeId");
            if ids.get(id)?.is_none()
                || self.references.get(child)?.is_none()
                || id.strip_prefix("turn-item:") != Some(child)
                || item["ordinal"].as_u64() != Some(ordinal)
                || item["nodeId"] != run["rootNodeId"]
                || !item.get("providerTurnId").is_some_and(Value::is_null)
                || !item.get("parentItemId").is_some_and(Value::is_null)
                || task["parentNodeId"] != run["rootNodeId"]
                || task["createdBy"] != "agent"
                || native["driver"] != "codex"
                || native["strength"] != "strong"
                || name.trim().is_empty()
                || !natives.insert(name)
                || ![item, task].iter().all(|v| local(self.target, run, v))
                || ["title", "prompt", "result"]
                    .iter()
                    .any(|k| item[*k] != task[*k])
            {
                return None;
            }
            reveal |= self.jump == Some(id);
            members.push(lane.with(id));
            key = key.with((id, s(item, "updatedAt"), s(task, "updatedAt")));
        }
        Some(Group {
            first,
            key,
            members,
            agents: true,
            reveal,
            hidden: false,
        })
    }
}

// worker/tasks::small takes at most 32768 chars. Do not hide an excerpt or
// pay for a full comparison of oversized or untrusted output every frame.
fn local(target: &ThreadTarget<'_>, run: &Value, v: &Value) -> bool {
    belongs(target, v)
        && finished(v)
        && v["runId"] == run["id"]
        && v["origin"] == "provider_native"
        && v["driver"] == "codex"
        && v["providerInstanceId"] == run["providerInstanceId"]
        && v["providerThreadId"] == run["providerThreadId"]
        && v["updatedAt"] == v["completedAt"]
        && v["parentItemId"].is_null()
        && v.get("childThreadId").is_some_and(Value::is_null)
        && v["context"]["guest"].is_null()
        && [
            "remoteChild",
            "workflow",
            "progress",
            "failure",
            "error",
            "runtimeRequestId",
            "backgroundTaskId",
        ]
        .iter()
        .all(|k| v[*k].is_null())
        && [
            "streaming",
            "truncated",
            "resultOmitted",
            "outputOmitted",
            "detailOmitted",
        ]
        .iter()
        .all(|k| v.get(*k).is_none_or(|v| v == false))
        && ["attemptId", "runAttemptId"]
            .iter()
            .all(|k| v[*k].is_null() || v[*k] == run["activeAttemptId"])
        && ["title", "prompt", "result"].iter().all(|k| {
            v[*k].as_str().is_some_and(|text| text.len() < 32768)
                || *k == "result" && v.get(*k).is_some_and(Value::is_null)
        })
}

pub(super) fn lane(env: &str, project: &str, thread: &str, row: &Value) -> Id {
    Id::new((
        "agent-row",
        env,
        project,
        thread,
        s(row, "providerInstanceId"),
    ))
}

#[derive(Clone, Copy)]
struct Seen {
    header: Id,
    pass: u64,
}

impl Groups {
    // Use the actual inner header response, not the language-dependent label or
    // a reconstruction of Frame / CollapsingHeader's private ID hierarchy.
    pub(in crate::chat) fn observe_agent(&self, ui: &Ui, item: &Value, header: &egui::Response) {
        if let Some(lane) = self.agent_lane {
            let key = lane.with(s(item, "id")).with(ui.ctx().viewport_id());
            let seen = Seen {
                header: header.id,
                pass: ui.ctx().cumulative_pass_nr(),
            };
            ui.data_mut(|d| d.insert_temp(key, seen));
        }
    }
}

// None means leave both the individual cards and their positions alone.
// On first rendering a group, preserve an already visible or opened child.
pub(super) fn enter(ui: &Ui, members: &[Id], blocked: bool) -> Option<bool> {
    let pass = ui.ctx().cumulative_pass_nr();
    let mut open = false;
    for member in members {
        let key = member.with(ui.ctx().viewport_id());
        if let Some(seen) = ui.data(|d| d.get_temp::<Seen>(key)) {
            if ui
                .ctx()
                .read_response(seen.header)
                .is_some_and(|r| r.has_focus() || r.is_pointer_button_down_on())
            {
                return None;
            }
            open |= seen.pass.checked_add(1) == Some(pass)
                || egui::collapsing_header::CollapsingState::load(ui.ctx(), seen.header)
                    .is_some_and(|s| s.is_open());
        }
    }
    if open
        && (blocked
            || !ui.is_enabled()
            || egui::Popup::is_any_open(ui.ctx())
            || ui.memory(|m| m.top_modal_layer().is_some())
            || ui.ctx().dragged_id().is_some()
            || ui.input(|i| {
                !i.focused
                    || i.pointer.any_down()
                    || i.pointer.any_released()
                    || i.raw.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Ime(_) | egui::Event::Key { pressed: true, .. }
                        )
                    })
            }))
    {
        return None;
    }
    Some(open)
}

#[cfg(test)]
mod tests;
