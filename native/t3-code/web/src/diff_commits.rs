//! Scope of a read-only web preview. Switching catalogs invalidates the commit
//! list and any selected SHA. Nothing in this state is persisted or sent to Git.
use crate::s;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const LIST_LIMIT: usize = 200; // review.getBranchCommits

#[derive(Debug)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub date: String,
}

#[derive(Debug, Default)]
pub enum Mode {
    #[default]
    Working,
    Branch,
    Loading,
    Failed,
    Commits {
        rows: Vec<Commit>,
        selected: Option<usize>,
        truncated: bool,
    },
}

impl Mode {
    pub fn commits(reply: &Value) -> Self {
        let Some(input) = reply["commits"].as_array() else {
            return Self::Failed;
        };
        let mut seen = BTreeSet::new();
        let mut rows = Vec::new();
        for row in input.iter().take(LIST_LIMIT) {
            let sha = s(row, "sha");
            if !matches!(sha.len(), 40 | 64)
                || !sha.bytes().all(|c| c.is_ascii_hexdigit())
                || !seen.insert(sha)
            {
                continue;
            }
            rows.push(Commit {
                sha: sha.to_owned(),
                subject: s(row, "subject").trim().to_owned(),
                date: s(row, "committedAt").to_owned(),
            });
        }
        if rows.is_empty() && !input.is_empty() {
            return Self::Failed;
        }
        Self::Commits {
            rows,
            selected: None,
            truncated: reply["truncated"] == true || input.len() > LIST_LIMIT,
        }
    }

    pub fn viewing_commits(&self) -> bool {
        !matches!(self, Self::Working | Self::Branch)
    }

    pub fn leave_checkout(&mut self) {
        if self.viewing_commits() {
            *self = Self::Branch;
        }
    }

    pub fn choose(&mut self, sha: &str) -> bool {
        let Self::Commits { rows, selected, .. } = self else {
            return false;
        };
        let Some(index) = rows.iter().position(|c| c.sha == sha) else {
            return false;
        };
        if *selected == Some(index) {
            return false;
        }
        *selected = Some(index);
        true
    }

    fn sha(&self) -> Option<&str> {
        let Self::Commits {
            rows,
            selected: Some(index),
            ..
        } = self
        else {
            return None;
        };
        rows.get(*index).map(|row| row.sha.as_str())
    }

    pub fn preview(&self, cwd: &str, whitespace: bool) -> Option<Value> {
        let mut input = json!({"cwd":cwd,"ignoreWhitespace":whitespace});
        match self {
            Self::Working => input["sourceKind"] = json!("working-tree"),
            Self::Branch => input["sourceKind"] = json!("branch-range"),
            _ => input["commitSha"] = json!(self.sha()?),
        }
        Some(input)
    }

    pub fn accepts(&self, cwd: &str, reply: &Value) -> bool {
        if !self.viewing_commits() {
            return true;
        }
        let Some(sha) = self.sha() else {
            return false;
        };
        let Some([patch]) = reply["sources"].as_array().map(Vec::as_slice) else {
            return false;
        };
        reply["cwd"] == cwd
            && patch["kind"] == "commit"
            && patch["headRef"] == sha
            && patch["diff"].is_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_full_hashes_from_this_list_can_be_compared() {
        let hash = "a".repeat(40);
        let long = "b".repeat(64);
        let mut mode = Mode::commits(&json!({"commits":[
            {"sha":"main"}, {"sha":"a".repeat(39)}, {"sha":"g".repeat(40)}, {"sha":hash},
            {"sha":hash}, {"sha":long,"subject":"Second"}
        ]}));
        assert!(matches!(&mode,Mode::Commits{rows,..} if rows.len()==2));
        assert!(mode.preview("/repo", false).is_none());
        for wrong in ["main", "aaaaaaa", &"c".repeat(40)] {
            assert!(!mode.choose(wrong));
        }
        assert!(mode.choose(&long));
        assert_eq!(
            mode.preview("/repo", true).unwrap(),
            json!({"cwd":"/repo","commitSha":long,"ignoreWhitespace":true})
        );
        assert!(!mode.choose(&long));
        assert!(mode.choose(&hash));
        assert_eq!(mode.sha(), Some(hash.as_str()));
    }

    #[test]
    fn checkout_change_discards_selected_hash_and_read_states() {
        let hash = "b".repeat(40);
        let mut mode = Mode::commits(&json!({"commits":[{"sha":hash}]}));
        assert!(mode.choose(&hash));
        for mut old in [mode, Mode::Loading, Mode::Failed] {
            old.leave_checkout();
            assert!(!old.choose(&hash));
            assert_eq!(
                old.preview("/next", false).unwrap(),
                json!({"cwd":"/next","sourceKind":"branch-range","ignoreWhitespace":false})
            );
        }
        let mut mode = Mode::default();
        mode.leave_checkout();
        assert_eq!(
            mode.preview("/next", false).unwrap()["sourceKind"],
            "working-tree"
        );
    }

    #[test]
    fn empty_unavailable_and_capped_lists_never_assume_the_first_commit() {
        let rows: Vec<_> = (0..201)
            .map(|v| json!({"sha":format!("{v:040x}")}))
            .collect();
        let mut mode = Mode::commits(&json!({"commits":rows}));
        assert!(matches!(&mode,Mode::Commits { rows, truncated:true,.. } if rows.len()==200));
        assert!(!mode.choose(rows[200]["sha"].as_str().unwrap()));
        for mode in [
            mode,
            Mode::Loading,
            Mode::Failed,
            Mode::commits(&json!({"commits":[]})),
            Mode::commits(&json!({})),
        ] {
            assert!(mode.preview("/repo", false).is_none());
        }
    }

    #[test]
    fn commit_reply_must_be_a_single_matching_patch_from_the_requested_checkout() {
        let hash = "c".repeat(40);
        let mut mode = Mode::commits(&json!({"commits":[{"sha":hash}]}));
        let patch = json!({"kind":"commit","headRef":hash,"diff":"+new"});
        let reply = json!({"cwd":"/repo","sources":[patch]});
        assert!(!mode.accepts("/repo", &reply));
        assert!(mode.choose(&hash));
        assert!(mode.accepts("/repo", &reply));
        assert!(!mode.accepts("/other", &reply));
        assert!(!mode.accepts("/repo", &json!({"cwd":"/repo","sources":[patch,patch]})));
        for field in ["headRef", "kind", "diff"] {
            let mut malformed = reply.clone();
            malformed["sources"][0][field] = Value::Null;
            assert!(!mode.accepts("/repo", &malformed));
        }
    }
}
