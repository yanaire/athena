//! Canonical addresses for workflows and tool calls. Resolve URLs through
//! the same repository and account bindings as the interactive client.
use super::*;
use super::{
    routing::*,
    trackers::{Tracker, domain},
};

impl Host {
    pub(crate) fn issue_scope(&self, pid: &str) -> Result<Value> {
        self.issue_scope_for(pid, None)
    }
    pub(crate) fn issue_scope_for(&self, pid: &str, scope: Option<&str>) -> Result<Value> {
        if let Some(binding) = self.database.record("issue-bindings", pid)? {
            ensure!(
                scope.is_none_or(|s| binding["scope"] == s),
                "Project is bound to a different scope"
            );
            return Ok(
                json!({"projectId":pid,"tracker":binding["tracker"],"host":domain(required(&binding,"tracker")?)?,"scope":binding["scope"]}),
            );
        }
        let project = self.project(pid)?;
        let mut choices = self
            .routes_for(&project, &json!({"scope":scope}))?
            .into_iter()
            .filter(|r| !r.is("bitbucket"));
        let route = choices
            .next()
            .context("No issue tracker for this project")?;
        ensure!(
            choices.next().is_none(),
            "Ambiguous repository. Bind an issue tracker or use a project with a single repository."
        );
        let remote = route.api.remote;
        Ok(
            json!({"projectId":pid,"tracker":remote.provider,"host":remote.host,"scope":remote.repo}),
        )
    }
    pub(crate) fn forge_address(&self, pid: &str, link: &str, issue: bool) -> Result<Value> {
        let url = url::Url::parse(link)?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none(),
            "Invalid item address"
        );
        let host = url.host_str().context("Missing item host")?;
        let parts = url.path().trim_matches('/').split('/').collect::<Vec<_>>();
        if issue && (host == "linear.app" || host.ends_with(".atlassian.net")) {
            let (tracker, key, workspace) = match parts.as_slice() {
                [workspace, "issue", key, ..] if host == "linear.app" => {
                    ("linear", *key, *workspace)
                }
                ["browse", key, ..] if host.ends_with(".atlassian.net") => ("jira", *key, host),
                _ => bail!("Unrecognized issue link"),
            };
            let scope = key
                .rsplit_once('-')
                .context("Expected a team or project key")?
                .0;
            let reference = json!({"projectId":pid,"tracker":tracker,"host":domain(tracker)?,"scope":scope,"key":key});
            let client = Tracker::load(self, &reference)?;
            ensure!(
                required(&client.connection, "workspace")?.eq_ignore_ascii_case(workspace),
                "This link belongs to another workspace"
            );
            return Ok(reference);
        }
        let index = parts
            .iter()
            .enumerate()
            .skip(2)
            .find_map(|(i, v)| {
                if (if issue {
                    *v == "issues"
                } else {
                    matches!(*v, "pull" | "pulls" | "merge_requests" | "pull-requests")
                }) && parts.get(i + 1).is_some_and(|n| n.parse::<u64>().is_ok())
                {
                    Some(i)
                } else {
                    None
                }
            })
            .context("Unrecognized issue or pull request address")?;
        let repo = parts[..index].join("/");
        let repo = repo.strip_suffix("/-").unwrap_or(&repo);
        client::validate_repo(repo)?;
        let n = positive(&json!(parts[index + 1]))?;
        let route = self.route(&json!({"projectId":pid,"host":host,"repository":repo}))?;
        let remote = route.api.remote;
        if issue {
            Ok(
                json!({"projectId":pid,"tracker":remote.provider,"host":remote.host,"scope":remote.repo,"key":n.to_string()}),
            )
        } else {
            Ok(json!({"projectId":pid,"host":remote.host,"repository":remote.repo,"number":n}))
        }
    }
}
