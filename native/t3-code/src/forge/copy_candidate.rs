//! A PR URL may be copied by a command only after the current paired
//! routing/detail fetch succeeded. The review UI can retain an older detail
//! after an error, even after the error banner has been dismissed.
use super::*;
use egui::Id;

pub(super) struct Read {
    scope: Id,
    serial: u64,
    pair: bool,
    routed: bool,
    loaded: bool,
}

impl Read {
    // Only current-serial, current-epoch replies reach this observer.
    pub(super) fn observe(slot: &mut Option<Self>, task: Task, ok: bool) {
        if !matches!(task, Task::Identity | Task::Detail) {
            return;
        }
        let Some(read) = slot else { return };
        if !ok || !read.pair {
            *slot = None;
        } else if task == Task::Identity {
            read.routed = true;
        } else {
            read.loaded = true;
        }
    }
}

impl App {
    fn reference_scope(&self) -> Option<(Id, &str)> {
        let f = &self.forge;
        if !f.pr() || !f.selected() {
            return None;
        }
        let pid = s(&f.reference, "projectId");
        let env = s(&self.config["environment"], "environmentId");
        let valid = |row: &Value| {
            row["deletedAt"].is_null()
                && row["archivedAt"].is_null()
                && row.get("environmentId").is_none_or(|e| e == env)
        };
        let mut matches = rows(&self.shell, "projects")
            .iter()
            .filter(|p| p["id"] == pid);
        let p = matches.next()?;
        let root = s(p, "workspaceRoot");
        let clock = self.jobs.provider_clock();
        if matches.next().is_some()
            || !valid(&self.shell)
            || !valid(p)
            || (!f.project.is_empty() && f.project != pid)
            || [pid, env, root].iter().any(|s| s.trim().is_empty())
            || !self.jobs.provider_catalog_ready(clock)
        {
            return None;
        }
        Some((
            Id::new((
                self.generation,
                f.epoch,
                env,
                clock,
                pid,
                root,
                s(&f.reference, "host"),
                s(&f.reference, "repository"),
                f.reference["number"].as_u64()?,
            )),
            root,
        ))
    }

    // fetch_entry submits these consecutively. Never combine separate reads.
    pub(super) fn note_pr_fetch(&mut self, task: Task) {
        if task == Task::Identity {
            self.forge.copy_read = self.reference_scope().map(|(scope, _)| Read {
                scope,
                serial: self.jobs.last_issued(),
                pair: false,
                routed: false,
                loaded: false,
            });
        } else if task == Task::Detail {
            let serial = self.jobs.last_issued();
            if let Some(read) = &mut self.forge.copy_read {
                read.pair = read.serial.checked_add(1) == Some(serial);
            }
        }
    }

    pub(crate) fn pr_copy_target(&self) -> Option<(Id, &str)> {
        let f = &self.forge;
        let read = f.copy_read.as_ref()?;
        if !read.pair
            || !read.routed
            || !read.loaded
            || !self.pr_account_ready()
            || self.fetching(Task::Write)
            || f.confirm.is_some()
            || f.editor.is_some()
        {
            return None;
        }
        let (scope, root) = self.reference_scope()?;
        if read.scope != scope {
            return None;
        }
        let account = &f.review.identity;
        let url = checked_url(&f.reference, &f.detail, account, root)?;
        Some((
            scope.with((read.serial, s(account, "accountId"), s(account, "viewer"))),
            url,
        ))
    }
}

// Only accept the exact hosted GitHub address. Remote data is not an
// instruction to trust an alternate host, query, fragment or encoded path.
fn checked_url<'a>(
    reference: &Value,
    detail: &'a Value,
    identity: &Value,
    root: &str,
) -> Option<&'a str> {
    let repo = s(reference, "repository");
    let (owner, name) = repo.split_once('/')?;
    let n = reference["number"].as_u64()?;
    let viewer = s(identity, "viewer");
    if n == 0
        || repo.len() > 512
        || [owner, name].iter().any(|part| {
            matches!(*part, "" | "." | "..")
                || part.starts_with('-')
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        || reference["host"] != "github.com"
        || ["projectId", "host", "repository", "number"]
            .iter()
            .any(|k| reference[*k] != detail[*k])
        || [identity, detail].iter().any(|v| {
            v["provider"] != "github" || v["host"] != "github.com" || v["workspaceRoot"] != root
        })
        || viewer.trim().is_empty()
        || !viewer.eq_ignore_ascii_case(s(detail, "viewer"))
        || s(identity, "accountId")
            .strip_prefix("github:github.com:")
            .is_none_or(|id| id.trim().is_empty())
        || identity["accountId"] != reference["expectedAccountId"]
    {
        return None;
    }
    let url = s(detail, "url");
    (url == format!("https://github.com/{repo}/pull/{n}")).then_some(url)
}

#[cfg(test)]
mod tests;
