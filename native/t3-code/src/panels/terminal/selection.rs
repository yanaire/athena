//! A short-lived tab preference, never a terminal handle. Only an explicit
//! panel visit can consume it, using that visit's normal desktop.terminals read.
use super::*;
use crate::{app::ThreadTarget, settings::Settings};
use std::collections::VecDeque;

const LIMIT: usize = 32;

#[derive(PartialEq)]
struct Owner {
    environment: String,
    project: String,
    root: String,
    checkout: Option<String>,
    thread: String,
    instance: String,
    profile: egui::Id,
    clock: (i64, u64),
}

fn profile(config: &Value, instance: &str) -> Option<egui::Id> {
    let mut providers = rows(config, "providers")
        .iter()
        .filter(|p| p["instanceId"] == instance);
    let p = providers.next()?;
    let driver = s(p, "driver");
    if instance.trim().is_empty()
        || providers.next().is_some()
        || driver.trim().is_empty()
        || p["enabled"] != true
        || p["installed"] != true
        || p["status"] != "ready"
        || p["availability"] == "unavailable"
        || p["auth"]["status"] != "authenticated"
    {
        return None;
    }
    let settings = &config["settings"];
    let local = &settings["providerInstances"][instance];
    if !settings.is_object()
        || !local
            .get("driver")
            .map_or(instance == driver, |v| v == driver)
    {
        return None;
    }
    // No provider configuration or account labels in the preference.
    Some(egui::Id::new((
        driver,
        local,
        &settings["providers"][driver],
        &p["auth"],
        &config["managedPolicy"],
    )))
}

impl Owner {
    fn current(
        target: &ThreadTarget<'_>,
        settings: &Settings,
        config: &Value,
        clock: (i64, u64),
    ) -> Option<Self> {
        let project = settings.ready_checkout(target)?;
        let detail = &target.detail["thread"];
        let id = s(&detail["modelSelection"], "instanceId");
        if target.thread.is_empty()
            || config["settings"]["projectSettingsOverrides"][target.project]["providerInstances"]
                [id]["enabled"]
                == false
            || config["environment"]["environmentId"] != target.env
            || [target.row, detail].into_iter().any(|r| !belongs(r, id))
        {
            return None;
        }
        Some(Self {
            environment: target.env.into(),
            project: target.project.into(),
            root: s(project, "workspaceRoot").into(),
            checkout: detail["worktreePath"].as_str().map(str::to_owned),
            thread: target.thread.into(),
            instance: id.into(),
            profile: profile(config, id)?,
            clock,
        })
    }

    fn tab(&self, v: &Value) -> Option<Tab> {
        let id = s(v, "terminalId");
        let generation = s(v, "generation");
        if id.trim().is_empty()
            || id.len() > 128
            || generation.trim().is_empty()
            || generation.len() > 128
            || v["threadId"] != self.thread
            || v["cwd"] != self.checkout.as_deref().unwrap_or(&self.root)
            || !match &self.checkout {
                Some(path) => v["worktreePath"] == *path,
                None => v.get("worktreePath").is_some_and(Value::is_null),
            }
            || !matches!(s(v, "status"), "running" | "exited")
        {
            return None;
        }
        Some(Tab {
            id: id.into(),
            generation: generation.into(),
        })
    }
}

fn belongs(row: &Value, id: &str) -> bool {
    row["modelSelection"]["instanceId"] == id
        && row["providerInstanceId"] == id
        && !matches!(s(&row["handoff"], "state"), "departing" | "departed")
}

#[derive(PartialEq)]
struct Tab {
    id: String,
    generation: String,
}

#[derive(Default)]
pub(super) struct Selection {
    saved: VecDeque<(Owner, Tab)>,
    visit: Option<Owner>,
    pending: Option<Tab>,
    pub(super) chosen: bool,
}

impl Terminals {
    fn begin(&mut self, thread: &str, owner: Option<Owner>, restore: bool) {
        if self.opened || !self.panes.is_empty() || !self.active.is_empty() {
            return;
        }
        let book = &mut self.selection;
        if let Some(index) = book.saved.iter().position(|(o, _)| o.thread == thread)
            && let Some((old, tab)) = book.saved.remove(index)
            && restore
        {
            // A closed session is not permission to create a replacement.
            self.opened = true;
            if owner.as_ref() == Some(&old) {
                book.pending = Some(tab);
            }
        }
        book.visit = owner;
    }

    fn park(&mut self, owner: Option<Owner>) -> Tools {
        let mut next = Tools::default();
        let book = &mut self.selection;
        if book.chosen
            && book.visit == owner
            && let Some(owner) = owner
            && let Some(pane) = self.panes.get(&self.active)
            && let Some(tab) = owner.tab(&pane.state)
            && tab.id == self.active
        {
            book.saved.push_front((owner, tab));
            book.saved.truncate(LIMIT);
        }
        next.terminals.selection.saved = std::mem::take(&mut book.saved);
        next
    }

    fn restore(&mut self, owner: Option<Owner>, list: &[Value]) {
        let Some(tab) = self.selection.pending.take() else {
            return;
        };
        if let Some(owner) = owner
            && Some(&owner) == self.selection.visit.as_ref()
            && self.active.is_empty()
            && self.panes.is_empty()
            && self.start_command.is_none()
            && let Some(row) = list.iter().find(|v| v["terminalId"] == tab.id)
            && list.iter().filter(|v| v["terminalId"] == tab.id).count() == 1
            && row["reset"] == true
            && owner.tab(row).as_ref() == Some(&tab)
        {
            self.active = tab.id;
            self.selection.chosen = true;
        }
    }
}

impl App {
    fn terminal_owner(&self) -> Option<Owner> {
        let target = self.command_target()?;
        let clock = self.jobs.provider_clock();
        if !self.jobs.provider_catalog_ready(clock)
            || self.jobs.busy(Job::PtyOpen)
            || self.jobs.busy(Job::PtyClose)
        {
            return None;
        }
        Owner::current(&target, &self.settings, &self.config, clock)
    }

    pub(super) fn terminal_choices_received(&mut self, list: &[Value]) {
        let owner = if self.tools.panel == Panel::Terminal
            && self.tools.terminals.selection.pending.is_some()
        {
            self.terminal_owner()
        } else {
            None
        };
        let terms = &mut self.tools.terminals;
        // Do not transfer an explicit choice to a replacement with the same id.
        if terms.selection.chosen
            && let Some(pane) = terms.panes.get(&terms.active)
        {
            let mut matches = list.iter().filter(|row| row["terminalId"] == terms.active);
            if matches
                .next()
                .is_none_or(|row| row["generation"] != pane.state["generation"])
                || matches.next().is_some()
            {
                terms.selection.chosen = false;
            }
        }
        terms.restore(owner, list);
    }

    pub(crate) fn check_terminal_profile(&mut self) {
        let config = &self.config;
        let clock = self.jobs.provider_clock();
        let valid = |o: &Owner| {
            config["environment"]["environmentId"] == o.environment
                && o.clock == clock
                && profile(config, &o.instance) == Some(o.profile)
        };
        let book = &mut self.tools.terminals.selection;
        book.saved.retain(|(o, _)| valid(o));
        if book.visit.as_ref().is_some_and(|o| !valid(o)) {
            book.visit = None;
            book.pending = None;
        }
    }

    pub(in crate::panels) fn begin_terminal_visit(&mut self, restore: bool) {
        let owner = self.terminal_owner();
        self.tools.terminals.begin(&self.thread, owner, restore);
    }

    pub(crate) fn tools_after_switch(&mut self) -> Tools {
        let owner = self.terminal_owner();
        self.tools.terminals.park(owner)
    }
}

#[cfg(test)]
mod tests;
