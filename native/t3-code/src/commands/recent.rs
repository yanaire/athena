//! The root palette uses only the current shell. No visit, mark-read, or
//! query is issued when opening it or drawing the section heading.
use super::{Ui, Value, rows, s, tr};
use t3_server::awareness;

const LIMIT: usize = 12;

pub(super) fn heading(ui: &mut Ui) {
    let title = egui::RichText::new(tr("Recent Threads", "최근 스레드"))
        .size(12.)
        .color(crate::theme::muted());
    ui.add(egui::Label::new(title).selectable(false));
}

fn last_use(row: &Value) -> i64 {
    // A present null means no user-authored turn. Only old shells omit
    // the field and fall back to the latest user-role message.
    let fields = if row.get("latestUserAuthoredMessageAt").is_some() {
        ["latestUserAuthoredMessageAt", "createdAt", "updatedAt"]
    } else {
        ["latestUserMessageAt", "updatedAt", "createdAt"]
    };
    let written = fields
        .into_iter()
        .find_map(|key| awareness::time(row, key))
        .unwrap_or_default();
    written.max(row["opens"]["openedAt"].as_i64().unwrap_or_default())
}

type Item<'a> = (&'a Value, &'a Value);

pub(super) fn ranked<'a>(
    candidates: impl Iterator<Item = Item<'a>>,
    current: &str,
    settings: &Value,
) -> impl Iterator<Item = Item<'a>> {
    let hidden = rows(settings, "hiddenThreadTags")
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|tag| settings["hideTaggedThreads"] == true && !tag.is_empty())
        .collect::<std::collections::HashSet<_>>();
    let mut top = Vec::with_capacity(LIMIT);
    for (owner, row) in candidates {
        let id = s(row, "id");
        if id == current
            || id != id.trim()
            || s(owner, "id") != s(owner, "id").trim()
            || !owner["archivedAt"].is_null()
            || !awareness::listed(row)
            || !row["delegatedFrom"].is_null()
            || !row["guestShare"].is_null()
            || matches!(
                s(&row["handoff"], "state"),
                "pending" | "moving" | "departing" | "departed"
            )
            || rows(row, "tags")
                .iter()
                .filter_map(Value::as_str)
                .any(|tag| hidden.contains(tag))
        {
            continue;
        }
        let score = last_use(row);
        // Insert behind existing ties, as with the fork's stable toSorted.
        // Hold only the first twelve; never build labels for discarded rows.
        let pos = top.partition_point(|(previous, _)| *previous >= score);
        if pos < LIMIT {
            if top.len() == LIMIT {
                top.pop();
            }
            top.insert(pos, (score, (owner, row)));
        }
    }
    top.into_iter().map(|(_, pair)| pair)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{PaletteTarget, PaletteVisit};
    use serde_json::json;

    #[test]
    fn authored_null_is_not_a_legacy_shell_or_a_mark_read() {
        let mut row = json!({
            "latestUserAuthoredMessageAt": null,
            "latestUserMessageAt":"1970-01-01T00:00:03.000Z",
            "createdAt":"1970-01-01T00:00:01.000Z",
            "updatedAt":"1970-01-01T00:00:08.000Z",
            "lastVisitedAt":"1970-01-01T00:00:09.000Z"
        });
        assert_eq!(last_use(&row), 1000);
        row["opens"] = json!({"openedAt":2000});
        assert_eq!(last_use(&row), 2000);
        row.as_object_mut()
            .unwrap()
            .remove("latestUserAuthoredMessageAt");
        assert_eq!(last_use(&row), 3000);
        row["latestUserMessageAt"] = json!("invalid");
        assert_eq!(last_use(&row), 8000);
        row["latestUserAuthoredMessageAt"] = json!("1970-01-01T01:00:04.000+01:00");
        assert_eq!(last_use(&row), 4000);
    }

    #[test]
    fn current_is_skipped_before_the_cut_and_equal_scores_keep_shell_order() {
        let visit = PaletteVisit {
            environment: "local".into(),
            project: "p".into(),
            thread: "t0".into(),
            generation: 1,
            clock: (1, 0),
            archived: false,
        };
        let mut shell = json!({
            "projects":[{"id":"p","workspaceRoot":"/p","title":"Example"}],
            "threads":(0..14).map(|i|json!({
                "id":format!("t{i}"),"projectId":"p","title":"Example"
            })).collect::<Vec<_>>()
        });
        let ids = |shell: &Value, query: &str| {
            visit
                .results(query, &Value::Null, shell, false)
                .into_iter()
                .filter_map(|(target, _)| match target {
                    PaletteTarget::Thread { thread, .. } => Some(thread),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&shell, " "),
            (1..=12).map(|i| format!("t{i}")).collect::<Vec<_>>()
        );
        shell["threads"][13]["opens"] = json!({"openedAt":1000});
        let recent = ids(&shell, "");
        assert_eq!(recent.len(), 12);
        assert_eq!(recent[0], "t13");
        assert_eq!(recent[11], "t11");
        assert_eq!(ids(&shell, "exAMPle").len(), 14);
    }

    #[test]
    fn only_visible_top_level_threads_can_take_recent_slots() {
        let owner = json!({"id":"p"});
        let items = [
            json!({"id":"agent","lineage":{"relationshipToParent":"subagent"}}),
            json!({"id":"shared","guestShare":{}}),
            json!({"id":"departed","handoff":{"state":"departed"}}),
            json!({"id":"delegated","delegatedFrom":{}}),
            json!({"id":"private","tags":["private"]}),
            json!({"id":"fork","lineage":{"relationshipToParent":"fork"}}),
        ];
        let settings = json!({"hideTaggedThreads":true,"hiddenThreadTags":[" private "]});
        let kept = ranked(items.iter().map(|item| (&owner, item)), "", &settings)
            .map(|(_, row)| s(row, "id"))
            .collect::<Vec<_>>();
        assert_eq!(kept, ["fork"]);
    }
}
