//! A repeat of the regular New Thread action may refocus the same blank
//! composer. The first action still uses launchThread: an empty persisted
//! conversation is not by itself a local draft or a fresh launch receipt.
use super::{App, Value, s};
use crate::{app::rows, commands::draft_provider_eligible, locale::tr};
use egui::Id;
use std::path::Path;

fn vacant(detail: &Value) -> bool {
    [
        "runs",
        "attempts",
        "nodes",
        "subagents",
        "providerSessions",
        "providerThreads",
        "providerTurns",
        "runtimeRequests",
        "messages",
        "plans",
        "turnItems",
        "checkpointScopes",
        "checkpoints",
        "contextHandoffs",
        "contextTransfers",
        "visibleTurnItems",
    ]
    .into_iter()
    .all(|k| detail[k].as_array().is_some_and(Vec::is_empty))
}

fn plain(row: &Value, thread: &str) -> bool {
    row["id"] == thread
        && row["createdBy"] == "user"
        && row["creationSource"] == "web"
        && row["interactionMode"] == "default"
        && row["lineage"]["rootThreadId"] == thread
        && row["lineage"]["parentThreadId"].is_null()
        && row["createdAt"] == row["updatedAt"]
        && !s(row, "createdAt").trim().is_empty()
        && row["modelSelection"]["instanceId"] == row["providerInstanceId"]
        && row["pullRequests"].as_array().is_some_and(Vec::is_empty)
        && [
            "branch",
            "worktreePath",
            "settledOverride",
            "settledAt",
            "snoozedUntil",
            "snoozedAt",
            "forkedFrom",
            "activeProviderThreadId",
            "pinnedAt",
            "guestShare",
            "handoff",
            "delegatedFrom",
            "toolOverrides",
            "pendingBackgroundTasks",
            "pendingRuntimeRequest",
            "latestVisibleMessage",
            "latestRunId",
            "activeRunId",
            "latestUserMessageAt",
            "latestUserAuthoredMessageAt",
            "archivedAt",
            "deletedAt",
        ]
        .into_iter()
        .all(|k| row[k].is_null())
}

// Bind the launch to a single visit. lastVisitedAt may advance independently.
fn stamp(origin: Id, generation: u64, row: &Value) -> Id {
    origin.with((
        generation,
        &row["id"],
        &row["createdAt"],
        &row["title"],
        &row["runtimeMode"],
        &row["modelSelection"],
    ))
}

pub(super) fn receipt(origin: Option<Id>, generation: u64, data: &Value) -> Option<(Id, u64)> {
    let origin = origin?;
    let sequence = data["sequence"].as_u64()?;
    let projection = &data["projection"];
    let row = &projection["thread"];
    (sequence > 0 && vacant(projection) && plain(row, data["threadId"].as_str()?))
        .then(|| (stamp(origin, generation, row), sequence))
}

impl App {
    // Called only after the existing chooser/shortcut barriers have passed.
    fn regular_origin(&self, project: &str) -> Option<(Id, Value)> {
        if self.project != project
            || self.commands.force_local
            || self.forge.awaiting_link()
            || self.settings.metrics.triage.is_some()
        {
            return None;
        }
        let target = self.command_target()?;
        let folder = self.settings.ready_checkout(&target)?;
        let root = s(folder, "workspaceRoot");
        let born = s(folder, "createdAt");
        if born.trim().is_empty()
            || folder["defaultThreadEnvMode"] == "worktree"
            || folder["isScratch"] == true
            || self.config["scratchWorkspaceRoot"]
                .as_str()
                .is_some_and(|s| Path::new(s) == Path::new(root))
            || !target.row["worktreePath"].is_null()
        {
            return None;
        }
        let clock = self.jobs.provider_clock();
        let selection = self.new_thread_selection(project)?;
        let mut providers = rows(&self.config, "providers")
            .iter()
            .filter(|p| p["instanceId"] == selection["instanceId"]);
        let provider = providers.next()?;
        if providers.next().is_some()
            || provider["auth"]["status"] != "authenticated"
            || !draft_provider_eligible(&self.config, provider, project)
            || !self.jobs.provider_catalog_ready(clock)
        {
            return None;
        }
        // No account strings, prompts, or authorization data are retained.
        let origin = Id::new((
            target.env,
            project,
            root,
            born,
            clock,
            &provider["driver"],
            &provider["auth"],
            &selection,
            &self.config["settings"]["defaultRuntimeMode"],
            tr("New thread", "새 대화"),
        ));
        Some((origin, selection))
    }

    fn same_blank(&self, origin: Id, selection: &Value) -> bool {
        let Some((expected, issued)) = self.commands.blank_visit else {
            return false;
        };
        let Some(target) = self.command_target() else {
            return false;
        };
        let Some(live) = self.jobs.current_revision() else {
            return false;
        };
        let current = &self.detail["thread"];
        self.fresh_composer
            && self.draft.text.is_empty()
            && self.draft.attachments.is_empty()
            && !self.queue.has_local_input()
            && !self.related.has_local_input()
            && self.settings.prefs.stash.is_empty()
            && !self.plan
            && !self.pending_sync
            && self.runtime == current["runtimeMode"]
            && self.selection() == *selection
            && selection == &current["modelSelection"]
            && self.runtime
                == self.config["settings"]["defaultRuntimeMode"]
                    .as_str()
                    .unwrap_or("approval-required")
            && current["title"] == tr("New thread", "새 대화")
            && live >= issued
            && self.shell["snapshotSequence"].as_u64() == Some(live)
            && target.row["status"] == "idle"
            && target.row["itemCount"] == 0
            && target.row["visibleItemCount"] == 0
            && [current, target.row].into_iter().all(|row| {
                plain(row, &self.thread) && stamp(origin, self.generation, row) == expected
            })
            && vacant(&self.detail)
    }

    pub(crate) fn ordinary_thread(&mut self, project: String) {
        let origin = self.regular_origin(&project);
        if origin
            .as_ref()
            .is_some_and(|(owner, selection)| self.same_blank(*owner, selection))
        {
            self.focus = true;
            return;
        }
        let before = self.jobs.last_issued();
        self.create(project);
        if let Some(ticket) = &mut self.pending_create
            && ticket.serial != before
            && ticket.serial == self.jobs.last_issued()
        {
            ticket.ordinary = origin.map(|(id, _)| id);
        }
    }
}
#[cfg(test)]
mod tests;
