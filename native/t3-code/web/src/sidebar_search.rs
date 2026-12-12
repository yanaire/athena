//! Keyboard cursor and request freshness for the sidebar's thread results.
//! A query string cannot identify a request: shell updates refresh the same
//! text, and clearing then typing it again must not resurrect an old result.
use crate::{rows, s};
use serde_json::Value;
use std::collections::HashSet;

pub fn normal(thread: &Value) -> bool {
    let lineage = &thread["lineage"];
    lineage["sideChat"] != true
        && lineage["workflowStep"] != true
        && lineage["relationshipToParent"] != "subagent"
}

#[derive(Default)]
pub struct Results {
    serial: u64,
    entries: Vec<Value>,
    cursor: usize,
    reveal: bool,
    pending: bool,
}

impl Results {
    pub fn start(&mut self) -> u64 {
        self.pending = true;
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    pub fn clear(&mut self) {
        self.start();
        self.pending = false;
        self.entries.clear();
        self.cursor = 0;
        self.reveal = false;
    }

    pub fn accepts(&self, serial: u64) -> bool {
        self.pending && self.serial == serial
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn entries(&self) -> &[Value] {
        &self.entries
    }

    pub fn active(&self) -> Option<usize> {
        (!self.entries.is_empty()).then_some(self.cursor)
    }

    pub fn current(&self) -> Option<&Value> {
        self.entries.get(self.cursor)
    }

    pub fn select(&mut self, id: &str) -> bool {
        let Some(index) = self.entries.iter().position(|v| s(v, "id") == id) else {
            return false;
        };
        self.reveal = false;
        let changed = self.cursor != index;
        self.cursor = index;
        changed
    }

    pub fn step(&mut self, down: bool) {
        let count = self.entries.len();
        if count > 0 {
            self.cursor = (self.cursor + if down { 1 } else { count - 1 }) % count;
            self.reveal = true;
        }
    }

    pub fn take_reveal(&mut self) -> Option<usize> {
        std::mem::take(&mut self.reveal)
            .then(|| self.active())
            .flatten()
    }

    fn live_projects(shell: &Value) -> HashSet<&str> {
        rows(shell, "projects")
            .iter()
            .filter(|p| p["deletedAt"].is_null())
            .map(|p| s(p, "id"))
            .filter(|id| !id.is_empty())
            .collect()
    }

    // A shell update can remove an entire project while an older response
    // remains on screen. Do not expose it for a click or Enter during refetch.
    pub fn retain_scope(&mut self, shell: &Value) {
        let projects = Self::live_projects(shell);
        if self
            .entries
            .iter()
            .any(|row| !projects.contains(s(row, "projectId")))
        {
            self.clear();
        }
    }

    pub fn update(&mut self, mut reply: Value, shell: &Value) {
        self.pending = false;
        let projects = Self::live_projects(shell);
        let mut seen = HashSet::new();
        let mut entries = reply
            .get_mut("threads")
            .and_then(Value::as_array_mut)
            .map(std::mem::take)
            .unwrap_or_default();
        entries.retain(|row| {
            let id = s(row, "id");
            !id.is_empty()
                && normal(row)
                && row["deletedAt"].is_null()
                && projects.contains(s(row, "projectId"))
                && seen.insert(id.to_owned())
        });
        let previous = self.current();
        let index = previous.and_then(|old| {
            entries
                .iter()
                .position(|row| row["id"] == old["id"] && row["projectId"] == old["projectId"])
        });
        self.reveal = self.reveal || index != Some(self.cursor);
        self.cursor = index.unwrap_or(0);
        self.entries = entries;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn shell() -> Value {
        json!({"projects":[{"id":"a"},{"id":"b"},{"id":"old","deletedAt":"gone"}]})
    }
    fn list(ids: &[&str]) -> Value {
        json!({"threads": ids.iter().map(|id|json!({"id":id,"projectId":"a"})).collect::<Vec<_>>()})
    }

    #[test]
    fn repeated_query_and_refresh_reject_older_completions() {
        let mut hits = Results::default();
        let first = hits.start();
        let refresh = hits.start();
        assert!(!hits.accepts(first));
        assert!(hits.accepts(refresh));
        hits.clear();
        assert!(!hits.accepts(refresh));
        let again = hits.start();
        assert!(hits.accepts(again));
        assert!(!hits.accepts(first));
        hits.update(list(&["t"]), &shell());
        assert!(!hits.accepts(again));
        let refresh = hits.start();
        hits.retain_scope(&json!({"projects":[{"id":"b"}]}));
        assert!(!hits.accepts(refresh));
        assert!(hits.current().is_none());
    }

    #[test]
    fn arrows_wrap_keep_identity_on_refresh_and_drop_removed_options() {
        let mut hits = Results::default();
        hits.step(false);
        assert_eq!(hits.active(), None);
        hits.update(list(&["t1", "t2", "t3"]), &shell());
        assert_eq!(hits.take_reveal(), Some(0));
        hits.step(false);
        assert_eq!(hits.take_reveal(), Some(2));
        hits.step(true);
        assert_eq!(hits.active(), Some(0));
        assert!(hits.select("t2"));
        assert_eq!(hits.take_reveal(), None);
        hits.update(list(&["t3", "t1", "t2"]), &shell());
        assert_eq!(hits.take_reveal(), Some(2));
        assert_eq!(s(hits.current().unwrap(), "id"), "t2");
        hits.update(list(&["t1"]), &shell());
        assert_eq!(hits.active(), Some(0));
        hits.update(list(&[]), &shell());
        assert!(hits.current().is_none());
        assert_eq!(hits.take_reveal(), None);
    }

    #[test]
    fn results_do_not_target_deleted_unknown_duplicate_or_child_rows() {
        let mut hits = Results::default();
        hits.update(
            json!({"threads":[
                {"id":"owner","projectId":"b"},
                {"id":"owner","projectId":"b"},
                {"id":"gone","projectId":"a","deletedAt":"gone"},
                {"id":"dead","projectId":"old"},
                {"id":"guest","projectId":"missing"},
                {"id":"child","projectId":"a","lineage":{"relationshipToParent":"subagent"}},
                {"id":"","projectId":"a"}
            ]}),
            &shell(),
        );
        assert_eq!(hits.entries().len(), 1);
        assert_eq!(s(hits.current().unwrap(), "id"), "owner");
        assert!(!hits.select("guest"));
        hits.clear();
        assert_eq!(hits.active(), None);
    }
}
