//! The window remembers source repositories, never task checkout paths,
//! file contents, Git action options, pending confirmations or credentials.
use super::*;
use std::collections::BTreeMap;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct RepositoryBook(BTreeMap<String, String>);

fn scope(environment: &str, project: &str, thread: &str) -> Option<String> {
    [environment, project, thread]
        .iter()
        .all(|id| !id.trim().is_empty())
        .then(|| json!([environment, project, thread]).to_string())
}

impl RepositoryBook {
    pub(crate) fn from_window(window: &Value) -> Self {
        serde_json::from_value(window["diffRepositories"].clone()).unwrap_or_default()
    }

    fn remember(&mut self, key: &str, source: &str) {
        if source.is_empty() {
            self.0.remove(key);
        } else {
            self.0.insert(key.to_owned(), source.to_owned());
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Repository {
    pub name: String,
    pub source: String,
    pub cwd: String,
}

impl Review {
    /// The picker and restore path use the same allow-list. A task may
    /// expose the same source at a new location; never reuse the old cwd.
    pub(super) fn repositories(
        &self,
        project: &str,
        worktree: Option<&str>,
    ) -> (Vec<Repository>, Vec<(String, String)>) {
        let mut available = vec![];
        let mut additional = vec![];
        for folder in rows(&self.folders, "folders")
            .iter()
            .filter(|f| f["state"] == "git")
        {
            let source = s(folder, "path");
            if source.trim().is_empty() {
                continue;
            }
            let name = s(folder, "name").to_owned();
            let cwd = if let Some(root) = worktree {
                if self.task["projectId"] != project || self.task["projectPath"] != root {
                    continue;
                }
                let Some(repo) = rows(&self.task, "repositories")
                    .iter()
                    .find(|r| r["repositoryPath"] == source)
                else {
                    additional.push((name, source.to_owned()));
                    continue;
                };
                s(repo, "worktreePath")
            } else {
                source
            };
            if !cwd.trim().is_empty() {
                available.push(Repository {
                    name,
                    source: source.to_owned(),
                    cwd: cwd.to_owned(),
                });
            }
        }
        (available, additional)
    }

    /// Remembering a Diff read is not permission to change the target
    /// of a branch/commit action or the thread's checkpoint comparison.
    pub(super) fn checkout(&self, root: String, git_diff: bool) -> String {
        if self.repo.is_empty() || (self.preview_only && (!git_diff || self.tab == 3)) {
            root
        } else {
            self.repo.clone()
        }
    }

    fn switch_checkout(&mut self, cwd: String, preview: bool) {
        self.preview_only = preview && !cwd.is_empty();
        self.repo = cwd;
        self.tab = 0;
        self.file.clear();
        self.excluded.clear();
        self.result = Value::Null;
        self.compare = Value::Null;
        self.history = Value::Null;
        self.selected_sha.clear();
        self.turn = 0;
        self.refs = Value::Null;
        self.pending = None;
        self.branch_picker = false;
        self.commit_window = false;
    }
}

impl App {
    fn repository_key(&self) -> Option<String> {
        scope(
            s(&self.config["environment"], "environmentId"),
            &self.project,
            &self.thread,
        )
    }

    pub(crate) fn resolving_repository(&self) -> bool {
        self.tools.review.restoring
    }

    pub(super) fn can_change_repository(&self) -> bool {
        let r = &self.tools.review;
        !r.branch_picker
            && !r.commit_window
            && r.pending.is_none()
            && ![Job::Commit, Job::Branches, Job::ChangeRepo]
                .into_iter()
                .any(|job| self.jobs.busy(job))
    }

    fn repository_scope_current(&self) -> bool {
        self.detail["thread"]["id"] == self.thread
            && self.detail["thread"]["projectId"] == self.project
            && !self.project_row().is_null()
    }

    pub(super) fn can_select_repository(&self) -> bool {
        !self.resolving_repository()
            && self.can_change_repository()
            && self.repository_scope_current()
            && self.repository_key().is_some()
            && !self.jobs.busy(Job::WorkspaceFolders)
            && !self.jobs.busy(Job::TaskFolder)
    }

    /// Only an explicit Diff open restores a selection. Do not open or
    /// retarget an action dialog simply because a thread became visible.
    pub(crate) fn begin_repository_restore(&mut self) -> bool {
        let saved = match self.repository_key() {
            Some(key) => self.diff_repositories.0.contains_key(&key),
            None => self.config.is_null() && !self.diff_repositories.0.is_empty(),
        };
        if !saved
            || self.thread.is_empty()
            || !self.can_change_repository()
            || self.tools.review.tab == 3
        {
            return false;
        }
        self.hold_repository_preview();
        if !self.detail.is_null() {
            self.scan_workspace();
        }
        true
    }

    pub(super) fn hold_repository_preview(&mut self) {
        self.tools.review.restoring = true;
        self.tools.review.folders = Value::Null;
        self.tools.review.task = Value::Null;
        self.discard_checkout_reads();
    }

    fn discard_checkout_reads(&mut self) {
        self.jobs.forget_checkout_reads();
        self.git = Value::Null;
        self.tools.diff = Value::Null;
    }

    pub(crate) fn invalidate_checkout(&mut self) {
        self.discard_checkout_reads();
        self.tools.review.switch_checkout(String::new(), false);
        self.tools.review.restoring = false;
        self.tools.review.folders = Value::Null;
        self.tools.review.task = Value::Null;
        self.jobs.forget_folder_reads();
    }

    pub(crate) fn folder_read_failed(&mut self) {
        // Failure isn't evidence that a checkout was removed. Keep the
        // saved hint for a later explicit retry; never use it as a path.
        if self.resolving_repository() || !self.tools.review.repo.is_empty() {
            self.invalidate_checkout();
            self.refresh_checkout();
        }
    }

    fn refresh_checkout(&mut self) {
        self.git_refresh();
        if self.tools.panel == Panel::Diff {
            self.load_review();
        }
    }

    /// Only the latest current-scope folder reads may resolve a hint.
    /// Both listing requests are independent, so either may arrive first.
    pub(crate) fn reconcile_repository(&mut self) {
        let r = &self.tools.review;
        if (!r.restoring && r.repo.is_empty())
            || self.config.is_null()
            || self.detail.is_null()
            || self.shell.is_null()
            || self.jobs.busy(Job::WorkspaceFolders)
            || self.jobs.busy(Job::TaskFolder)
            || !r.folders["folders"].is_array()
        {
            return;
        }
        let Some(key) = self.repository_key() else {
            self.folder_read_failed();
            return;
        };
        if !self.repository_scope_current() {
            self.folder_read_failed();
            return;
        }
        let source = self
            .diff_repositories
            .0
            .get(&key)
            .map(String::as_str)
            .unwrap_or("");
        let options = r
            .repositories(
                &self.project,
                self.detail["thread"]["worktreePath"].as_str(),
            )
            .0;
        let target = options.iter().find(|item| item.source == source);
        let cwd = target.map(|item| item.cwd.as_str()).unwrap_or("");
        if !r.restoring && cwd == r.repo {
            return;
        }
        if r.restoring && self.tools.panel != Panel::Diff {
            self.invalidate_checkout();
            self.git_refresh();
            return;
        }
        if target.is_none() {
            self.diff_repositories.remember(&key, "");
        }
        let changed = cwd != self.tools.review.repo;
        self.tools.review.restoring = false;
        if changed {
            self.set_checkout(cwd.to_owned(), true);
        } else {
            self.refresh_checkout();
        }
    }

    pub(super) fn preview_source(&self) -> Option<String> {
        let review = &self.tools.review;
        review
            .repositories(
                &self.project,
                self.detail["thread"]["worktreePath"].as_str(),
            )
            .0
            .into_iter()
            .find(|item| item.cwd == review.repo)
            .map(|item| item.source)
    }

    pub(super) fn choose_repository(&mut self, source: String) {
        if !self.can_select_repository() {
            return;
        }
        let Some(key) = self.repository_key() else {
            return;
        };
        let cwd = if source.is_empty() {
            String::new()
        } else {
            let options = self
                .tools
                .review
                .repositories(
                    &self.project,
                    self.detail["thread"]["worktreePath"].as_str(),
                )
                .0;
            let Some(target) = options.into_iter().find(|item| item.source == source) else {
                return;
            };
            target.cwd
        };
        self.diff_repositories.remember(&key, &source);
        self.set_checkout(cwd, false);
    }

    fn set_checkout(&mut self, cwd: String, preview: bool) {
        self.discard_checkout_reads();
        self.tools.review.switch_checkout(cwd, preview);
        self.refresh_checkout();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_roundtrip_scopes_choices_and_clears_only_the_requested_thread() {
        let a = scope("e", "p", "a").unwrap();
        let b = scope("e", "p", "b").unwrap();
        let mut book = RepositoryBook::default();
        book.remember(&a, "/project/api");
        book.remember(&b, "/project/web");
        let saved = json!({"diffRepositories":book});
        let mut reloaded = RepositoryBook::from_window(&saved);
        assert_eq!(reloaded.0[&a], "/project/api");
        assert_eq!(reloaded.0[&b], "/project/web");
        for key in [scope("other", "p", "a"), scope("e", "other", "a")] {
            assert!(!reloaded.0.contains_key(&key.unwrap()));
        }
        assert!(scope("", "p", "a").is_none());
        assert_ne!(scope("a:b", "c", "d"), scope("a", "b:c", "d"));
        reloaded.remember(&a, "");
        assert!(!reloaded.0.contains_key(&a));
        assert_eq!(reloaded.0[&b], "/project/web");
        assert!(
            RepositoryBook::from_window(&json!({"diffRepositories":42}))
                .0
                .is_empty()
        );
    }

    fn review() -> Review {
        Review {
            folders: json!({"folders":[
                {"name":"api","state":"git","path":"/project/api"},
                {"name":"web","state":"git","path":"/project/web"},
                {"name":"docs","state":"plain","path":"/project/docs"},
                {"name":"removed","state":"missing","path":"/project/removed"}
            ]}),
            task: json!({"projectId":"p","projectPath":"/tasks/t","repositories":[
                {"repositoryPath":"/project/web","worktreePath":"/tasks/t/web"},
                {"repositoryPath":"/project/removed","worktreePath":"/tasks/t/removed"}
            ]}),
            ..Review::default()
        }
    }

    #[test]
    fn restore_accepts_only_a_listed_source_and_resolves_the_current_task_checkout() {
        let mut r = review();
        let (root, extra) = r.repositories("p", None);
        assert!(extra.is_empty());
        assert_eq!(root.len(), 2);
        assert_eq!(root[1].cwd, "/project/web");
        let (task, extra) = r.repositories("p", Some("/tasks/t"));
        assert_eq!(task.len(), 1);
        assert_eq!(task[0].source, "/project/web");
        assert_eq!(task[0].cwd, "/tasks/t/web");
        assert_eq!(extra, [("api".to_owned(), "/project/api".to_owned())]);
        assert!(r.repositories("other", Some("/tasks/t")).0.is_empty());
        assert!(r.repositories("p", Some("/tasks/stale")).0.is_empty());
        r.task["repositories"][0]["worktreePath"] = "/tasks/t/new-web".into();
        assert_eq!(
            r.repositories("p", Some("/tasks/t")).0[0].cwd,
            "/tasks/t/new-web"
        );
        r.folders["folders"][1]["state"] = "missing".into();
        assert!(r.repositories("p", Some("/tasks/t")).0.is_empty());
        assert!(
            r.repositories("p", None)
                .0
                .iter()
                .all(|repo| repo.source != "/project/web")
        );
    }

    #[test]
    fn restored_diffs_do_not_retarget_actions_carry_pending_confirmations_or_change_checkpoints() {
        let mut r = review();
        r.pending = Some((
            "git.runStackedAction",
            json!({"cwd":"/before"}),
            "old".into(),
        ));
        r.commit_window = true;
        r.branch_picker = true;
        r.selected_sha = "old".into();
        r.history = json!({"commits":[{"sha":"old"}]});
        r.compare = json!({"oldContents":"old"});
        r.switch_checkout("/project/web".into(), true);
        assert_eq!(r.checkout("/project".into(), true), "/project/web");
        assert_eq!(r.checkout("/project".into(), false), "/project");
        assert!(r.pending.is_none() && !r.commit_window && !r.branch_picker);
        assert!(r.history.is_null() && r.compare.is_null() && r.selected_sha.is_empty());
        r.tab = 3;
        assert_eq!(r.checkout("/project".into(), true), "/project");
        r.switch_checkout("/project/api".into(), false);
        assert_eq!(r.checkout("/project".into(), false), "/project/api");
        r.switch_checkout(String::new(), true);
        assert_eq!(r.checkout("/project".into(), true), "/project");
        assert!(!r.preview_only);
    }
}
