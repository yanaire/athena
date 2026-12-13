//! Scoped projection evidence only. Existing eligibility and policy checks
//! run independently, including just before a selection reaches the app.
use super::{Item, ThreadTarget, Value, Visit, filters, handoff, items, rows, s};
use handoff::Verdict;

#[derive(PartialEq)]
pub(super) struct Transfer {
    instance: String,
    driver: Option<String>,
    run: String,
    outcome: Verdict,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Barrier {
    /// No *additional* restriction. Never an authorization or availability result.
    Existing,
    /// A continuation-family mismatch: show a disabled tab, not its search results.
    Provider,
    /// This account can be examined but its models cannot be picked.
    Instance,
}

pub(super) fn blocked_reason() -> &'static str {
    crate::locale::tr(
        "Start a new chat to switch providers.",
        "제공자를 전환하려면 새 대화를 시작하세요.",
    )
}

impl Transfer {
    pub(super) fn read(target: &ThreadTarget<'_>, current: &str) -> Option<Self> {
        let detail = target.detail;
        let meta = &detail["thread"];
        let shell = target.row;
        if [
            "modelSelection",
            "providerInstanceId",
            "activeProviderThreadId",
            "historyOrigin",
            "updatedAt",
        ]
        .into_iter()
        .any(|k| shell.get(k) != meta.get(k))
            || s(meta, "providerInstanceId") != current
        {
            return None;
        }
        let runs = rows(detail, "runs");
        // The original uses a non-null runtime, not an item count or queued
        // draft. At least one non-held run witnesses latestUnheldRun: a
        // cancelled run excluded by outlivedBeforeStart has an earlier witness.
        if !runs
            .iter()
            .any(|r| r["status"] != "queued" || r.get("queueHeld").is_none_or(|v| v == false))
        {
            return None;
        }
        let active = runs.iter().rev().find(|r| {
            matches!(
                s(r, "status"),
                "preparing" | "starting" | "running" | "waiting"
            )
        });
        let summary = active.or_else(|| runs.last())?;
        if shell["latestRunId"] != summary["id"]
            || shell["status"] != summary["status"]
            || shell.get("activeRunId") != Some(active.map_or(&Value::Null, |r| &r["id"]))
        {
            return None;
        }
        let outcome = handoff::assess(detail, target.thread, current);
        if outcome == Verdict::Unverified {
            return None;
        }
        let driver = rows(detail, "providerSessions")
            .iter()
            .rev()
            .find(|v| v["providerInstanceId"] == current)
            .and_then(|v| v["driver"].as_str())
            .filter(|v| !v.is_empty())
            .map(String::from);
        Some(Self {
            instance: current.into(),
            driver,
            run: s(summary, "id").into(),
            outcome,
        })
    }

    pub(super) fn rejects(&self, detail: &Value, thread: &str, next: &str) -> bool {
        handoff::started_change(detail, thread, &self.instance, next) != Verdict::Allowed
    }
}

impl Visit {
    pub(super) fn entries<'a>(&self, config: &'a Value) -> Vec<Item<'a>> {
        let mut list = items(config, &self.project);
        let Some(link) = &self.transfer else {
            return list;
        };
        if link.outcome == Verdict::Allowed {
            return list;
        }
        let profile = filters::provider(config, &link.instance);
        let driver = link.driver.as_deref().or_else(|| {
            profile
                .and_then(|v| v["driver"].as_str())
                .filter(|v| !v.is_empty())
        });
        // Current native snapshots usually omit continuation. Never invent a
        // group from a driver, account name or slug.
        let group = profile
            .and_then(|row| row["continuation"]["groupKey"].as_str())
            .filter(|g| !g.is_empty());
        for row in &mut list {
            if row.key.instance == link.instance {
                continue;
            }
            row.barrier = if driver.is_some_and(|d| d != row.driver)
                || group.is_some_and(|g| row.group != Some(g))
            {
                Barrier::Provider
            } else {
                Barrier::Instance
            };
        }
        list
    }
}
