//! The sidebar badge counts workers, not pending deliveries. Derive only a
//! number from the current projection; no child thread or provider is opened.
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) fn running_subagents<'a>(projection: &'a Value, latest: Option<&Value>) -> usize {
    if latest.is_some_and(|run| run["status"] == "rolled_back") {
        return 0;
    }

    // The provider roster may precede the matching turn item that supplies
    // its child id. Keep the first non-null child for each logical task.
    let mut by_task = HashMap::new();
    let mut remember = |key: &'a str, task: &'a Value| {
        let child = by_task.entry(key).or_insert(None);
        if child.is_none() {
            *child = task["childThreadId"].as_str();
        }
    };
    let active = projection["thread"]["activeProviderThreadId"].as_str();
    for provider in projection["providerThreads"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if active.is_some_and(|id| provider["id"] != id) {
            continue;
        }
        for task in provider["pendingBackgroundTasks"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if task["kind"] == "subagent"
                && let Some(id) = task["taskId"].as_str().filter(|s| !s.is_empty())
            {
                remember(id, task);
            }
        }
    }

    let rolled_back: HashSet<_> = projection["runs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|run| run["status"] == "rolled_back")
        .filter_map(|run| run["id"].as_str())
        .collect();
    for item in projection["turnItems"].as_array().into_iter().flatten() {
        if item["type"] != "subagent"
            || !matches!(
                item["status"].as_str(),
                Some("pending" | "running" | "waiting")
            )
            || item["owedDelivery"] == true
            || item["runId"]
                .as_str()
                .is_some_and(|id| rolled_back.contains(id))
        {
            continue;
        }
        let app_id = item["subagentId"]
            .as_str()
            .filter(|id| item["origin"] == "app_owned" && !id.is_empty());
        let native_id = item["nativeItemRef"]["nativeId"]
            .as_str()
            .filter(|id| !id.is_empty());
        if let Some(id) = app_id.or(native_id).or_else(|| item["id"].as_str()) {
            remember(id, item);
        }
    }

    // Follow-ups sent to one child share a badge. Unlinked tasks count separately.
    let mut children = HashSet::new();
    by_task
        .into_values()
        .filter(|child| child.is_none_or(|id| children.insert(id)))
        .count()
}
