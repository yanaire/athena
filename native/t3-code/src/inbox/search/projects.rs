//! One ranked list for drawing and navigation. A project match never
//! becomes a server hit, even when a duplicate or stale reply is rejected.
use super::{Value, rows, s};
use crate::inbox::{chrome::paint::project_name, navigation};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use t3_server::awareness;

pub(super) struct Hit {
    pub row: Value,
    pub local: bool,
    pub receipt_changed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Exact,
    Title,
    Project,
    Message,
}

fn project_terms<'a>(
    shell: &'a Value,
    config: &Value,
    query: &'a str,
) -> HashMap<&'a str, Vec<&'a str>> {
    // Leave quoted phrases to literal message/title search.
    if query.is_empty() || query.contains('"') {
        return HashMap::new();
    }
    let words: Vec<_> = query.split_whitespace().collect();
    let scratch = config["scratchWorkspaceRoot"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(Path::new);
    let mut projects = HashMap::new();
    for project in rows(shell, "projects") {
        let title = s(project, "title").trim();
        if title.is_empty()
            || title == s(project, "id")
            || project["isScratch"] == true
            || scratch == Some(Path::new(s(project, "workspaceRoot")))
            || project_name(project) != title
        {
            continue;
        }
        let name = title.to_lowercase();
        let rest: Vec<_> = words
            .iter()
            .copied()
            .filter(|w| !name.contains(w))
            .collect();
        if rest.len() < words.len() {
            projects.insert(s(project, "id"), rest);
        }
    }
    projects
}

// A visit may update only the read watermark and open counters in the
// shell (db/visits.rs). Keep the row in place, not its earlier authority.
fn same_except_visit(old: &Value, now: &Value) -> bool {
    let (Some(a), Some(b)) = (old.as_object(), now.as_object()) else {
        return false;
    };
    a.keys()
        .chain(b.keys())
        .all(|k| matches!(k.as_str(), "opens" | "lastVisitedAt") || a.get(k) == b.get(k))
}

// Keep only opaque checkout identities for this query. A replacement
// project with the same id cannot inherit a late hit from its predecessor.
pub(super) fn checkouts(shell: &Value) -> HashSet<egui::Id> {
    let mut roots = HashMap::new();
    let mut ids = HashMap::new();
    for project in rows(shell, "projects") {
        let root = Path::new(s(project, "workspaceRoot"));
        *roots.entry(root).or_insert(0usize) += 1;
        *ids.entry(s(project, "id")).or_insert(0usize) += 1;
    }
    rows(shell, "projects")
        .iter()
        .filter(|p| {
            let root = s(p, "workspaceRoot");
            !root.trim().is_empty()
                && roots.get(Path::new(root)) == Some(&1)
                && ids.get(s(p, "id")) == Some(&1)
                && p["deletedAt"].is_null()
                && p["archivedAt"].is_null()
        })
        .map(checkout)
        .collect()
}

fn checkout(p: &Value) -> egui::Id {
    egui::Id::new((
        s(p, "id"),
        s(p, "workspaceRoot"),
        s(p, "createdAt"),
        p.get("environmentId"),
    ))
}

pub(super) fn ranked(
    shell: &Value,
    results: &Value,
    config: &Value,
    query: &str,
    issued: &HashSet<egui::Id>,
) -> Vec<Hit> {
    let env = s(&config["environment"], "environmentId");
    if query.is_empty() || env.is_empty() || env.trim() != env {
        return Vec::new();
    }
    let mut server = HashMap::new();
    let mut slots = 50usize;
    for (index, hit) in rows(results, "threads").iter().enumerate() {
        let title = s(hit, "title").to_lowercase();
        let rank = if title.trim() == query {
            Rank::Exact
        } else if title.contains(query) {
            Rank::Title
        } else {
            Rank::Message
        };
        if rank != Rank::Message {
            slots = slots.saturating_sub(1);
        }
        // Reserve even rejected ids: no fallback to a different local row.
        server
            .entry(s(hit, "id"))
            .and_modify(|old| *old = None)
            .or_insert(Some((hit, rank, index)));
    }

    let terms = project_terms(shell, config, query);
    let current = checkouts(shell);
    let allowed = rows(shell, "projects")
        .iter()
        .filter_map(|p| {
            let key = checkout(p);
            (current.contains(&key) && issued.contains(&key)).then_some(s(p, "id"))
        })
        .collect::<HashSet<_>>();
    let matches = |row: &Value| {
        let Some(rest) = terms.get(s(row, "projectId")) else {
            return false;
        };
        let title = s(row, "title");
        !title.trim().is_empty()
            && (rest.is_empty() || {
                let title = title.to_lowercase();
                rest.iter().all(|word| title.contains(word))
            })
    };
    let mut candidates = rows(shell, "threads")
        .iter()
        .filter(|row| {
            if !awareness::listed(row)
                || !row["delegatedFrom"].is_null()
                || navigation::leaving(row)
            {
                return false;
            }
            match server.get(s(row, "id")) {
                Some(Some((hit, _, _))) => hit == row || same_except_visit(hit, row),
                Some(None) => false,
                None => slots > 0 && matches(row),
            }
        })
        .collect::<Vec<_>>();

    // take_scoped requires unique live thread, project and matching environment.
    // The old grouped renderer also omitted rows with no project in the shell.
    let scoped = navigation::take_scoped(&mut candidates, shell, env, |_| true);
    // Retain the same local result budget. A server row matching both
    // a project and message may rank higher but must not push a previously
    // visible local result beyond the fifty-title limit.
    let locals = scoped
        .iter()
        .filter(|t| !server.contains_key(s(t, "id")))
        .take(slots)
        .count();
    let mut extra = slots - locals;
    let mut list = Vec::new();
    for (index, row) in scoped.into_iter().enumerate() {
        let origin = server.get(s(row, "id")).copied().flatten();
        let (rank, order) = match origin {
            Some((_, rank @ (Rank::Exact | Rank::Title), i)) => (rank, i),
            Some(_) if extra > 0 && matches(row) => {
                extra -= 1;
                (Rank::Project, index)
            }
            None if slots > 0 => {
                slots -= 1;
                (Rank::Project, index)
            }
            // Overflow metadata matches still keep their server message hit.
            Some((_, _, i)) => (Rank::Message, i),
            None => continue,
        };
        if allowed.contains(s(row, "projectId")) {
            list.push((
                rank,
                order,
                Hit {
                    row: row.clone(),
                    local: origin.is_none(),
                    receipt_changed: origin.is_some_and(|(hit, _, _)| hit != row),
                },
            ));
        }
    }
    list.sort_by_key(|(rank, index, _)| (*rank, *index));
    list.into_iter().map(|(_, _, hit)| hit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_terms_complete_a_title_without_relabeling_any_server_hit() {
        let config = json!({"environment":{"environmentId":"here"}});
        let shell = json!({"projects":[
            {"id":"p","title":"Pi","workspaceRoot":"/p"},
            {"id":"q","title":"Pi","workspaceRoot":"/q"},
            {"id":"k","title":"실험실","workspaceRoot":"/k"},
            {"id":"s","title":"Pi","workspaceRoot":"/s","isScratch":true}
        ],"threads":[
            {"id":"one","projectId":"p","title":"Publish docs"},
            {"id":"two","projectId":"q","title":"Docs for app"},
            {"id":"three","projectId":"k","title":"연구 계획"},
            {"id":"four","projectId":"s","title":"Publish docs"},
            {"id":"already","projectId":"p","title":"Add API docs"}
        ]});
        let results = json!({"threads":[shell["threads"][4]]});
        let found = |query: &str| {
            ranked(&shell, &results, &config, query, &checkouts(&shell))
                .into_iter()
                .filter(|hit| hit.local)
                .map(|hit| s(&hit.row, "id").to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(found("pi docs"), ["one", "two"]);
        assert_eq!(found("docs   pi publish"), ["one"]);
        assert_eq!(found("실험실 계획"), ["three"]);
        assert!(found("pi 다른").is_empty());
        assert!(found("\"pi docs\"").is_empty());
        assert!(found("").is_empty());
        assert_eq!(results["threads"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn title_and_project_precede_messages_without_reclassifying_a_server_hit() {
        let config = json!({"environment":{"environmentId":"here"}});
        let a = json!({"id":"a","projectId":"home","title":"Notes"});
        let b = json!({"id":"b","projectId":"p","title":"Release review"});
        let c = json!({"id":"c","projectId":"p","title":"Atlas 2"});
        let d = json!({"id":"d","projectId":"p","title":"ATLAS"});
        let e = json!({"id":"e","projectId":"p","title":"First plan"});
        let mut shell = json!({"projects":[
            {"id":"home","title":"Home","workspaceRoot":"/h"},
            {"id":"p","title":"Atlas","workspaceRoot":"/p"}
        ],"threads":[a,b,c,d,e]});
        let results = json!({"threads":[a,b,c,d]});
        let show = |shell: &Value| {
            ranked(shell, &results, &config, "atlas", &checkouts(shell))
                .into_iter()
                .map(|hit| (s(&hit.row, "id").to_owned(), hit.local, hit.receipt_changed))
                .collect::<Vec<_>>()
        };
        let mut expected = vec![
            ("d".to_owned(), false, false),
            ("c".to_owned(), false, false),
            ("b".to_owned(), false, false),
            ("e".to_owned(), true, false),
            ("a".to_owned(), false, false),
        ];
        assert_eq!(show(&shell), expected);
        shell["threads"][3]["lastVisitedAt"] = json!("now");
        expected[0].2 = true;
        assert_eq!(show(&shell), expected);
        shell["threads"][3]["runtimeMode"] = json!("other");
        assert_eq!(show(&shell), expected[1..]);
        shell["projects"][1]["workspaceRoot"] = json!("/h");
        assert!(show(&shell).is_empty());
    }
}
