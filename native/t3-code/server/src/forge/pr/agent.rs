//! Branch-based operations shared by the agent and native source control.
//! Resolve through the project's registered remote before building any URL.
use super::*;
use client::Remote;

fn by_head(route: &Route, branch: &str) -> Result<Option<u64>> {
    let api = &route.api;
    let path = if route.is("github") {
        let owner = api
            .remote
            .repo
            .split('/')
            .next()
            .context("Missing repository owner")?;
        format!(
            "pulls?state=open&head={}&per_page=100",
            escape(&format!("{owner}:{branch}"))
        )
    } else if route.is("gitlab") {
        format!(
            "merge_requests?state=opened&source_branch={}&per_page=100",
            escape(branch)
        )
    } else if route.is("bitbucket") {
        format!(
            "pullrequests?state=OPEN&q={}",
            escape(&format!(
                "source.branch.name=\"{}\"",
                branch.replace('"', "\\\"")
            ))
        )
    } else {
        "pulls?state=open&limit=100".to_string()
    };
    let data = api.repo(&path)?;
    let all = if data.is_array() {
        arr(&data)
    } else {
        list(&data, "values")
    };
    let mut matched = Vec::new();
    for pr in all {
        let head = first(&pr["head"], &["ref"])
            .or_else(|| first(pr, &["source_branch"]))
            .or_else(|| first(&pr["source"]["branch"], &["name"]));
        let source = first(&pr["head"]["repo"], &["full_name"])
            .or_else(|| first(&pr["source"]["repository"], &["full_name"]));
        if head != Some(branch)
            || source.is_some_and(|v| !v.eq_ignore_ascii_case(&api.remote.repo))
            || (pr["source_project_id"].is_number()
                && pr["source_project_id"] != pr["target_project_id"])
        {
            continue;
        }
        matched.push(positive(
            &pr[if route.is("gitlab") {
                "iid"
            } else if route.is("bitbucket") {
                "id"
            } else {
                "number"
            }],
        )?);
    }
    ensure!(
        matched.len() < 2,
        "More than one open pull request for this branch. Supply a number."
    );
    Ok(matched.first().copied())
}
fn reference(route: &Route, number: u64) -> Value {
    let r = &route.api.remote;
    let part = match r.provider.as_str() {
        "gitlab" => "-/merge_requests",
        "bitbucket" => "pull-requests",
        "github" => "pull",
        _ => "pulls",
    };
    json!({"projectId":route.project["id"],"host":r.host,"repository":r.repo,"number":number,
        "url":format!("https://{}/{}/{part}/{number}",r.host,r.repo)})
}
impl Host {
    fn agent_route(&self, project: &str, cwd: &Path, args: &Value) -> Result<Route> {
        let mut list = self.routes_for(&self.project(project)?, args)?;
        if list.len() > 1
            && let Ok(remote) = Repo::new(cwd).run(&["remote", "get-url", "origin"])
            && let Ok(wanted) = Remote::parse(&remote)
        {
            list.retain(|r| r.api.remote == wanted);
        }
        ensure!(
            list.len() == 1,
            "Select the project repository with a matching remote"
        );
        Ok(list.pop().unwrap())
    }
    pub(crate) fn pull_target(&self, pid: &str, cwd: &Path, input: &Value) -> Result<Value> {
        if let Some(url) = input["url"].as_str() {
            let mut target = self.forge_address(pid, url, false)?;
            for key in ["repository", "host", "number"] {
                ensure!(
                    input[key].is_null() || target[key] == input[key],
                    "Conflicting pull request identifiers"
                );
            }
            target["url"] = json!(url);
            return Ok(target);
        }
        let route = self.agent_route(pid, cwd, input)?;
        let number = if input["number"].is_null() {
            let repo = Repo::new(cwd);
            let branch = repo
                .head()
                .context("Detached branch. Specify a PR number.")?;
            let remote = Remote::parse(&repo.run(&["remote", "get-url", "origin"])?)?;
            ensure!(
                remote == route.api.remote,
                "Specify a number for another repository"
            );
            by_head(&route, &branch)?.context("No open pull request for this branch")?
        } else {
            positive(&input["number"])?
        };
        Ok(reference(&route, number))
    }
    pub(crate) fn prepare_pull(&self, pid: &str, cwd: &Path, input: &Value) -> Result<Value> {
        ensure!(
            !flag(input, "private"),
            "This host does not support private pull requests. Nothing was pushed."
        );
        let route = self.agent_route(pid, cwd, &Value::Null)?;
        let api = &route.api;
        ensure!(is_supported(&route), "Unsupported pull request host");
        let repo = Repo::new(cwd);
        let default = repo.head();
        let head = first(input, &["head"])
            .or(default.as_deref())
            .context("Specify a head branch")?;
        repo.check_branch(head)?;
        let sha = repo.commit(&format!("refs/heads/{head}"))?;
        let base = if let Some(name) = first(input, &["base"]) {
            name.to_string()
        } else {
            let data = api.repo("")?;
            first(&data, &["default_branch"])
                .or_else(|| first(&data["mainbranch"], &["name"]))
                .context("Specify a base branch")?
                .to_string()
        };
        repo.check_branch(&base)?;
        ensure!(head != base, "Head and base must differ");
        required(input, "title")?;
        let draft = flag(input, "draft");
        ensure!(
            !draft || route.is("github") || route.is("gitlab"),
            "Draft PRs unavailable on this host"
        );
        let pushes = repo.run(&["remote", "get-url", "--push", "--all", "origin"])?;
        ensure!(
            pushes.lines().count() == 1 && Remote::parse(&pushes)? == api.remote,
            "The push destination differs from this repository"
        );
        Ok(
            json!({"remote":pushes,"head":head,"sha":sha,"base":base,"account":route.identity()?["accountId"]}),
        )
    }
    pub(crate) fn create_pull(
        &self,
        pid: &str,
        cwd: &Path,
        input: &Value,
        confirmed: &Value,
    ) -> Result<Value> {
        let action = self.prepare_pull(pid, cwd, input)?;
        ensure!(
            &action == confirmed,
            "The account, destination or head changed. Request the push again."
        );
        let head = required(&action, "head")?;
        let base = required(&action, "base")?;
        let sha = required(&action, "sha")?;
        let route = self.agent_route(pid, cwd, &Value::Null)?;
        let repo = Repo::new(cwd);
        let api = &route.api;
        let title = required(input, "title")?;
        let body = s(input, "body");
        let draft = flag(input, "draft");
        let existing = by_head(&route, head)?;
        // Pin what will reach the host even if a concurrent process changes
        // the local branch while a push hook is running. Never force.
        repo.run(&[
            "push",
            "--porcelain",
            "origin",
            &format!("{sha}:refs/heads/{head}"),
        ])?;
        let number = if let Some(n) = existing {
            n
        } else {
            let (path, args, key) = match api.remote.provider.as_str() {
                "gitlab" => (
                    "merge_requests",
                    json!({"title":if draft{format!("Draft: {title}")}else{title.to_owned()},"description":body,
                    "source_branch":head,"target_branch":base}),
                    "iid",
                ),
                "bitbucket" => (
                    "pullrequests",
                    json!({"title":title,"description":body,"source":{"branch":{"name":head}},"destination":{"branch":{"name":base}}}),
                    "id",
                ),
                "forgejo" => (
                    "pulls",
                    json!({"title":title,"body":body,"head":head,"base":base}),
                    "number",
                ),
                _ => (
                    "pulls",
                    json!({"title":title,"body":body,"draft":draft,"head":head,"base":base}),
                    "number",
                ),
            };
            let created = api
                .change("POST", path, &args)
                .context("Branch pushed. Verify the pull request list before retrying creation.")?;
            positive(&created[key])
                .context("Check the host for the new pull request before retrying")?
        };
        let mut out = reference(&route, number);
        out["created"] = json!(existing.is_none());
        out["headBranch"] = json!(head);
        out["headSha"] = json!(sha);
        if existing.is_none()
            && !list(input, "labels").is_empty()
            && let Err(e) = actions::write(
                &route,
                number,
                &json!({"labels":input["labels"],"applied":true}),
                "pullRequests.setLabels",
            )
        {
            out["note"] = json!(format!("Created, but labels were not applied: {e}"));
        }
        Ok(out)
    }
}
