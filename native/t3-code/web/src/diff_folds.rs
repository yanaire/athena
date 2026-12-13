//! Partition only complete, unambiguous, ordinary git patches. Offsets refer
//! to the original UTF-8 response: no reconstructing text or extra file reads.
use crate::{rows, s};
use serde_json::Value;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;

pub struct File {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    pub range: Range<usize>,
}

#[derive(PartialEq)]
struct Scope {
    cwd: String,
    kind: String,
    base: String,
    head: String,
}

#[derive(Default)]
pub struct Folds {
    files: Vec<File>,
    // The enclosing component is keyed to session/environment/project/thread.
    // Keep only the last few sets of folded paths while that panel is mounted.
    recent: VecDeque<(Scope, BTreeSet<String>)>,
}

impl Folds {
    pub fn load(&mut self, cwd: &str, reply: &Value) {
        self.files.clear();
        let [source] = rows(reply, "sources") else {
            return;
        };
        if reply["cwd"] != cwd || reply["incomplete"] == true {
            return;
        }
        let Some(files) = partition(source) else {
            return;
        };
        let scope = Scope {
            cwd: cwd.to_owned(),
            kind: s(source, "kind").to_owned(),
            base: s(source, "baseRef").to_owned(),
            head: s(source, "headRef").to_owned(),
        };
        let mut folded = self
            .recent
            .iter()
            .position(|(key, _)| key == &scope)
            .and_then(|i| self.recent.remove(i))
            .map(|(_, set)| set)
            .unwrap_or_default();
        let names: BTreeSet<_> = files.iter().map(|file| file.path.as_str()).collect();
        folded.retain(|path| names.contains(path.as_str()));
        self.files = files;
        self.recent.push_front((scope, folded));
        self.recent.truncate(8);
    }

    pub fn files(&self) -> &[File] {
        &self.files
    }

    pub fn collapsed(&self, file: &File) -> bool {
        self.recent
            .front()
            .is_some_and(|(_, set)| set.contains(&file.path))
    }

    pub fn all_collapsed(&self) -> bool {
        !self.files.is_empty() && self.files.iter().all(|file| self.collapsed(file))
    }

    pub fn toggle(&mut self, index: Option<usize>) -> bool {
        let Some((_, folded)) = self.recent.front_mut() else {
            return false;
        };
        if let Some(index) = index {
            let Some(file) = self.files.get(index) else {
                return false;
            };
            if !folded.remove(&file.path) {
                folded.insert(file.path.clone());
            }
        } else if folded.len() == self.files.len() {
            folded.clear();
        } else {
            folded.extend(self.files.iter().map(|file| file.path.clone()));
        }
        true
    }
}

fn partition(source: &Value) -> Option<Vec<File>> {
    let input = rows(source, "files");
    let text = s(source, "diff");
    if !matches!(
        s(source, "kind"),
        "working-tree" | "branch-range" | "commit"
    ) || source["truncated"] != false
        || source["patchesDeferred"] == true
        || !(1..=512).contains(&input.len())
        || !text.ends_with('\n')
        || text.contains('\0')
    {
        return None;
    }
    // Compare the entire expected header; never split a filename on spaces.
    // Unknown quoting, renames, reordered or missing records all stay raw.
    let mut seen = BTreeSet::new();
    let mut ends = text
        .match_indices("\ndiff --git ")
        .map(|(i, _)| i + 1)
        .chain([text.len()]);
    let mut files = Vec::with_capacity(input.len());
    let mut start = 0;
    for row in input {
        let path = s(row, "path");
        let end = ends.next()?;
        let file = File {
            path: path.to_owned(),
            additions: row["additions"].as_u64()?,
            deletions: row["deletions"].as_u64()?,
            range: start..end,
        };
        if !row["previousPath"].is_null()
            || !seen.insert(path)
            || path
                .split('/')
                .any(|part| matches!(part, "" | "." | "..") || part != part.trim())
            || !path.chars().all(|c| {
                c.is_alphanumeric()
                    || (c.is_ascii_graphic() && !matches!(c, '"' | '\\'))
                    || c == ' '
            })
            || !matches_patch(&file, s(row, "changeType"), &text[start..end])
        {
            return None;
        }
        files.push(file);
        start = end;
    }
    (start == text.len()).then_some(files)
}

fn matches_patch(file: &File, kind: &str, text: &str) -> bool {
    let path = &file.path;
    let mut lines = text.lines();
    if lines.next() != Some(format!("diff --git a/{path} b/{path}").as_str()) {
        return false;
    }
    let (old, new) = match kind {
        "new" => ("/dev/null".to_owned(), format!("b/{path}")),
        "deleted" => (format!("a/{path}"), "/dev/null".to_owned()),
        "change" => (format!("a/{path}"), format!("b/{path}")),
        _ => return false,
    };
    let mut lines = lines.skip_while(|line| {
        [
            "index ",
            "old mode ",
            "new mode ",
            "deleted file mode ",
            "new file mode ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
    });
    if lines.next().map(|s| s.trim_end_matches('\t')) != Some(format!("--- {old}").as_str())
        || lines.next().map(|s| s.trim_end_matches('\t')) != Some(format!("+++ {new}").as_str())
    {
        return false;
    }
    hunk_counts(lines) == Some((file.additions, file.deletions))
}

// Do not fold a partial hunk even if its visible + and - counts happen to
// match the metadata. A final "No newline" marker consumes neither side.
fn hunk_counts<'a>(lines: impl Iterator<Item = &'a str>) -> Option<(u64, u64)> {
    fn count(range: &str) -> Option<u64> {
        let (start, length) = range.split_once(',').unwrap_or((range, "1"));
        start.parse::<u64>().ok()?;
        length.parse().ok()
    }
    let (mut old, mut new) = (0u64, 0u64);
    let (mut added, mut removed) = (0, 0);
    for line in lines {
        match line.as_bytes().first()? {
            b'@' if old == 0 && new == 0 => {
                let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
                let (a, b) = ranges.split_once(" +")?;
                old = count(a)?;
                new = count(b)?;
            }
            b'+' => {
                new = new.checked_sub(1)?;
                added += 1;
            }
            b'-' => {
                old = old.checked_sub(1)?;
                removed += 1;
            }
            b' ' => {
                old = old.checked_sub(1)?;
                new = new.checked_sub(1)?;
            }
            b'\\' if line.starts_with("\\ ") => (),
            _ => return None,
        }
    }
    (old == 0 && new == 0 && (added > 0 || removed > 0)).then_some((added, removed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(kind: &str) -> Value {
        let mut files = vec![];
        let mut diff = String::new();
        for path in ["a b.txt", "src/예시.rs"] {
            files.push(json!({"path":path,"changeType":"change","additions":2,"deletions":1}));
            diff.push_str(&format!("diff --git a/{path} b/{path}\nindex f1f..e6c 100644\n--- a/{path}\t\n+++ b/{path}\t\n@@ -1,2 +1,2 @@\n context\r\n-original\n+diff --git a/new b/new\n@@ -9,0 +9 @@ fn name\n+end\n\\ No newline at end of file\n"));
        }
        json!({"cwd":"/root","sources":[{"kind":kind,"truncated":false,"diff":diff,"files":files}]})
    }

    #[test]
    fn raw_sections_round_trip_even_with_spaces_crlf_multiple_hunks_and_header_content() {
        let mut state = Folds::default();
        for kind in ["working-tree", "branch-range", "commit"] {
            let reply = sample(kind);
            let raw = s(&reply["sources"][0], "diff");
            state.load("/root", &reply);
            assert_eq!(state.files().len(), 2);
            assert_eq!(
                state
                    .files()
                    .iter()
                    .map(|p| &raw[p.range.clone()])
                    .collect::<String>(),
                raw
            );
            assert_eq!(state.files()[1].path, "src/예시.rs");
        }
    }

    #[test]
    fn added_and_deleted_files_honor_dev_null_and_mode_headers() {
        for (kind, old, new, mode, hunk, added, removed) in [
            (
                "new",
                "/dev/null",
                "b/test",
                "new file",
                "@@ -0,0 +1 @@\n+item",
                1,
                0,
            ),
            (
                "deleted",
                "a/test",
                "/dev/null",
                "deleted file",
                "@@ -1 +0,0 @@\n-item",
                0,
                1,
            ),
        ] {
            let patch = format!(
                "diff --git a/test b/test\n{mode} mode 100644\n--- {old}\n+++ {new}\n{hunk}\n"
            );
            let source = json!({"kind":"working-tree","truncated":false,"diff":patch,
                "files":[{"path":"test","changeType":kind,"additions":added,"deletions":removed}]});
            assert_eq!(partition(&source).unwrap()[0].range, 0..patch.len());
        }
    }

    #[test]
    fn malformed_or_partial_inputs_do_not_offer_a_partial_file_list() {
        let mut state = Folds::default();
        let sample = sample("working-tree");
        state.load("/other", &sample);
        assert!(state.files().is_empty());
        let edits = [
            ("/incomplete", json!(true)),
            ("/sources/0/truncated", json!(true)),
            ("/sources/0/patchesDeferred", json!(true)),
            ("/sources/0/files/0/additions", json!(9)),
            ("/sources/0/files/1/path", json!("a b.txt")),
            ("/sources/0/files/1/previousPath", json!("before")),
            ("/sources/0/files/0/changeType", json!("deleted")),
            ("/sources/0/files/1/path", json!("src/예시.r")),
            (
                "/sources/0/files",
                json!([sample["sources"][0]["files"][0]]),
            ),
        ];
        for (pointer, value) in edits {
            let mut response = sample.clone();
            response["incomplete"] = json!(false);
            response["sources"][0]["patchesDeferred"] = json!(false);
            response["sources"][0]["files"][1]["previousPath"] = Value::Null;
            *response.pointer_mut(pointer).unwrap() = value;
            state.load("/root", &sample);
            state.load("/root", &response);
            assert!(state.files().is_empty(), "{pointer}");
        }
    }

    #[test]
    fn ambiguous_or_binary_patches_do_not_hide_other_text() {
        let source = &sample("commit")["sources"][0];
        for (needle, replacement) in [
            (
                "--- a/a b.txt",
                "Binary files a/a b.txt and b/a b.txt differ",
            ),
            ("--- a/a b.txt", "--- a/a b.txt.more"),
            ("@@ -1,2 +1,2 @@", "@@ -1,9 +1,2 @@"),
            ("@@ -1,2 +1,2 @@", "@@ combined @@"),
            ("diff --git a/a b.txt", "diff --git \"a/a b.txt\""),
            ("+end\n", "+end\ndiff --git a/fake b/fake\n"),
            ("+end\n", "+end\0\n"),
        ] {
            let mut candidate = source.clone();
            candidate["diff"] = json!(s(source, "diff").replace(needle, replacement));
            assert!(partition(&candidate).is_none(), "{replacement}");
        }
        for special in [
            "sub\\file",
            "a\nb",
            "a\tb",
            "../outside",
            "a\"b",
            "test\u{202e}txt",
            "foo/ bar",
        ] {
            let mut candidate = source.clone();
            candidate["files"][0]["path"] = json!(special);
            candidate["diff"] = json!(s(source, "diff").replace("a b.txt", special));
            assert!(partition(&candidate).is_none(), "{special:?}");
        }
    }

    #[test]
    fn paths_stay_in_the_current_checkout_scope_and_only_for_the_last_eight_views() {
        let mut state = Folds::default();
        let one = sample("working-tree");
        state.load("/root", &one);
        assert!(state.toggle(Some(1)));
        assert!(!state.toggle(Some(2)));
        assert!(!state.collapsed(&state.files()[0]));
        assert!(state.collapsed(&state.files()[1]));
        state.load("/root", &sample("branch-range"));
        assert!(!state.collapsed(&state.files()[1]));
        state.toggle(None);
        assert!(state.all_collapsed());
        state.toggle(None);
        assert!(!state.all_collapsed());
        let mut other = one.clone();
        other["cwd"] = json!("/other");
        state.load("/other", &other);
        assert!(!state.collapsed(&state.files()[1]));
        state.load("/root", &one);
        assert!(state.collapsed(&state.files()[1]));
        for n in 1..=8 {
            let mut another = sample("commit");
            another["sources"][0]["headRef"] = json!(format!("{n:040x}"));
            state.load("/root", &another);
            assert!(!state.collapsed(&state.files()[1]));
            state.toggle(Some(1));
        }
        state.load("/root", &one);
        assert!(!state.collapsed(&state.files()[1]));
    }
}
