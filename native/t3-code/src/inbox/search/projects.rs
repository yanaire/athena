//! Project + thread title matches are read-only suggestions from the live
//! shell. Never merge them into the server result, its menu or a folder.
use super::{App, Response, Ui, Value, rows, s};
use crate::inbox::{chrome::paint::project_name, navigation, row_release_is_valid};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use t3_server::awareness;

fn suggestions<'a>(
    shell: &'a Value,
    results: &Value,
    config: &Value,
    query: &str,
) -> Vec<&'a Value> {
    // This is a field match, not a replacement for literal message search.
    // Leave quoted phrases and all server rows to their owner.
    if query.is_empty() || query.contains('"') {
        return Vec::new();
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
    if projects.is_empty() {
        return Vec::new();
    }
    let hits = rows(results, "threads");
    let reserved: HashSet<_> = hits.iter().map(|row| s(row, "id")).collect();
    let mut candidates = rows(shell, "threads")
        .iter()
        .filter(|row| {
            let Some(rest) = projects.get(s(row, "projectId")) else {
                return false;
            };
            if reserved.contains(s(row, "id"))
                || !awareness::listed(row)
                || !row["delegatedFrom"].is_null()
                || navigation::leaving(row)
                || s(row, "title").trim().is_empty()
            {
                return false;
            }
            if rest.is_empty() {
                return true;
            }
            let title = s(row, "title").to_lowercase();
            rest.iter().all(|word| title.contains(word))
        })
        .collect::<Vec<_>>();
    navigation::take_scoped(
        &mut candidates,
        shell,
        s(&config["environment"], "environmentId"),
        |_| true,
    )
}

impl App {
    /// Navigation-only blocks before and after the server results, respectively.
    pub(crate) fn project_search_rows(&self, query: &str) -> (Vec<Value>, Vec<Value>) {
        if !self.settings.thread_snapshot_ready()
            || !self.jobs.provider_catalog_ready(self.jobs.provider_clock())
            || self.pending_sync
        {
            return Default::default();
        }
        let direct = rows(&self.results, "threads")
            .iter()
            .filter(|row| s(row, "title").to_lowercase().contains(query))
            .count();
        if direct >= 50 {
            return Default::default();
        }
        let hits = suggestions(&self.shell, &self.results, &self.config, query)
            .into_iter()
            .take(50 - direct)
            .cloned()
            .collect();
        // Keep a direct title hit ahead of contextual matches. With only
        // message matches, show the metadata matches first. Preserve the
        // existing server block and the user's grouping within it.
        if direct > 0 {
            (Vec::new(), hits)
        } else {
            (hits, Vec::new())
        }
    }

    pub(crate) fn show_project_hits(&mut self, ui: &mut Ui, hits: &[Value]) {
        for row in hits {
            self.project_search_row(ui, row);
        }
    }

    fn project_search_row(&mut self, ui: &mut Ui, row: &Value) {
        // A shell-only hit has a distinct widget identity even if that same
        // thread later becomes a server hit. No group action or context menu.
        let id = (
            "sidebar-project-hit",
            self.inbox.search.source,
            self.generation,
            super::key(row),
        );
        let r = ui
            .push_id(id, |ui| self.paint_list_row(ui, row, false))
            .inner;
        if self.inbox.search.activate_project_hit(&r)
            && self.open_search_row(ui.ctx(), row, true)
            && r.clicked_by(egui::PointerButton::Primary)
        {
            self.skip_clicked_reveal();
        }
    }
}

impl super::Search {
    fn activate_project_hit(&mut self, r: &Response) -> bool {
        if !self.project_ready || !r.enabled() {
            return false;
        }
        let button = egui::PointerButton::Primary;
        let primary = r.clicked_by(button);
        let token = (r.id, r.interact_rect);
        if r.ctx.input(|i| i.pointer.button_pressed(button))
            && (primary || r.is_pointer_button_down_on())
        {
            self.press = Some(token);
        }
        r.clicked() && row_release_is_valid(r) && (!primary || self.press.take() == Some(token))
    }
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
            suggestions(&shell, &results, &config, query)
                .into_iter()
                .map(|row| s(row, "id"))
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
}
