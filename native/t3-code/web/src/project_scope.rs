//! Guard the single-environment Rust web view. The original index ignores
//! archived projects (_chat.index.tsx) and groups use the current environment
//! (sidebarProjectGrouping.ts). Server list order is the fallback here; this
//! is not the upstream updated_at ordering or a persistent choice store.
use crate::{rows, s};
use serde_json::Value;

pub fn environment(config: &Value) -> &str {
    s(&config["environment"], "environmentId")
}

/// The Rust server returns projects and threads directly for both normal and
/// compactShell requests. Untagged snapshots are meaningful only on the fresh
/// subscription created *after* the config for this visit. Reject contradictory
/// explicit scope metadata rather than picking an identically named project.
pub fn matches_snapshot(snapshot: &Value, env: &str) -> bool {
    let local = |v: &Value| v["environmentId"].is_null() || v["environmentId"] == env;
    local(snapshot)
        && ["projects", "threads"].iter().all(|k| {
            snapshot[k]
                .as_array()
                .is_some_and(|list| list.iter().all(local))
        })
}

pub fn active(project: &Value) -> bool {
    !s(project, "id").trim().is_empty()
        && project["archivedAt"].is_null()
        && project["deletedAt"].is_null()
}

pub fn archived(project: &Value) -> bool {
    !s(project, "id").trim().is_empty()
        && !s(project, "archivedAt").trim().is_empty()
        && project["deletedAt"].is_null()
}

/// Keep an existing usable selection through reorder and refresh. An absent
/// or archived project is never a fallback target for a fresh composer.
pub fn select<'a>(snapshot: &'a Value, current: &str) -> Option<&'a str> {
    let mut ids = rows(snapshot, "projects")
        .iter()
        .filter(|project| active(project))
        .map(|p| s(p, "id"));
    ids.clone().find(|p| *p == current).or_else(|| ids.next())
}

pub fn navigation_marker(environment: &str) -> String {
    format!("t3:home:{environment}")
}

/// Legacy /thread/<id> links are still accepted. History written by this
/// app and /threads/<environment>/<id> must belong to the current visit.
pub fn route(path: &str, env: &str, state: Option<&str>) -> Option<String> {
    let decode = |part: &str| {
        percent_encoding::percent_decode_str(part)
            .decode_utf8()
            .ok()
            .map(|s| s.into_owned())
    };
    let id = if let Some(id) = path.strip_prefix("/thread/") {
        id
    } else if let Some(pair) = path.strip_prefix("/threads/") {
        let (target, id) = pair.split_once('/')?;
        if target.is_empty() || decode(target)? != env {
            return None;
        }
        id
    } else {
        return Some(String::new());
    };
    if state
        .and_then(|s| s.strip_prefix("t3:home:"))
        .is_some_and(|saved| saved != env)
        || id.is_empty()
        || id.contains('/')
    {
        return None;
    }
    decode(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn first_active_not_first_row_or_pin_and_no_fallback_to_archive() {
        let mut snapshot = json!({"projects":[
            {"id":"archive","archivedAt":"2026-01-02"},
            {"id":"removed","deletedAt":"now"},
            {},{"id":" "},{"id":"a"},{"id":"z"},{"id":"pin","pinnedAt":"now"}]});
        assert_eq!(select(&snapshot, ""), Some("a"));
        assert_eq!(select(&snapshot, "missing"), Some("a"));
        assert_eq!(select(&snapshot, "archive"), Some("a"));
        assert_eq!(select(&snapshot, "z"), Some("z"));
        snapshot["projects"].as_array_mut().unwrap().reverse();
        assert_eq!(select(&snapshot, "z"), Some("z"));
        for p in snapshot["projects"].as_array_mut().unwrap() {
            p["archivedAt"] = json!("now");
        }
        assert_eq!(select(&snapshot, "z"), None);
        assert_eq!(select(&Value::Null, ""), None);
    }

    #[test]
    fn scope_is_not_inferred_from_equal_ids_or_an_old_sequence() {
        let mut shell =
            json!({"snapshotSequence":7,"projects":[{"id":"p"}],"threads":[{"id":"t"}]});
        assert!(matches_snapshot(&shell, "B"));
        shell["projects"][0]["environmentId"] = json!("A");
        assert!(!matches_snapshot(&shell, "B"));
        assert!(matches_snapshot(&shell, "A"));
        shell["threads"][0]["environmentId"] = json!("B");
        assert!(!matches_snapshot(&shell, "A"));
        shell["threads"] = json!([]);
        shell["environmentId"] = json!("B");
        assert!(!matches_snapshot(&shell, "A"));
        assert!(!matches_snapshot(&json!({"projects":[]}), "B"));
        assert!(!matches_snapshot(&Value::Null, ""));
    }

    #[test]
    fn preserve_explicit_links_but_not_stale_environment_or_history() {
        let a = navigation_marker("A");
        assert_eq!(
            route("/thread/t%20one", "A", Some(&a)).as_deref(),
            Some("t one")
        );
        assert_eq!(route("/thread/t", "B", Some(&a)), None);
        assert_eq!(route("/threads/A/t", "B", None), None);
        assert_eq!(route("/threads/%41/t", "A", None).as_deref(), Some("t"));
        assert_eq!(route("/thread/t", "A", None).as_deref(), Some("t"));
        assert_eq!(route("/", "A", None).as_deref(), Some(""));
        assert_eq!(route("/thread/%FF", "A", None), None);
    }
}
