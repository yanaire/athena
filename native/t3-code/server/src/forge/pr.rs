//! Pull requests. Every mutation resolves the project and account again.
//! GitHub GraphQL IDs from nested objects are checked against the PR first.
use super::*;
use super::{
    client::{self, Api, escape},
    documents::*,
    routing::*,
};

mod actions;
mod activity;
mod agent;
mod checks;
mod diff;
mod files;
pub(super) mod guide;
mod listing;
mod reads;
mod stack;
pub(super) mod watch;

fn observed() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn is_supported(route: &Route) -> bool {
    matches!(
        route.api.remote.provider.as_str(),
        "github" | "gitlab" | "forgejo" | "bitbucket"
    )
}

fn caps(route: &Route) -> Value {
    let github = route.is("github");
    let gitlab = route.is("gitlab");
    let forgejo = route.is("forgejo");
    let actions = if github {
        json!([
            "merge",
            "ready",
            "draft",
            "close",
            "reopen",
            "delete-branch",
            "update-branch",
            "enable-auto-merge",
            "disable-auto-merge",
            "revert",
            "approve-workflows"
        ])
    } else if gitlab {
        json!(["merge", "close", "reopen", "update-branch"])
    } else {
        json!(["merge", "close", "reopen"])
    };
    let review = if github || forgejo {
        json!(["comment", "approve", "request-changes"])
    } else {
        json!(["comment", "approve"])
    };
    let methods = if github || forgejo {
        json!(["merge", "squash", "rebase"])
    } else {
        json!(["merge", "squash", "fast-forward"])
    };
    json!({"diff":true,"comment":true,"actions":actions,"mergeMethods":methods,"deleteBranch":github,
        "updateMethods":if github{json!(["merge","rebase"])}else if gitlab{json!(["rebase"])}else{json!([])},
        "search":true,"reactions":github,"mentions":true,"referenceSigils":if gitlab{json!(["#","!"])}else{json!(["#"])},
        "viewedFiles":if github{"host"}else{"environment"},
        "review":{"inlineComment":github||forgejo,"rangeComment":github,"reply":github||gitlab,"resolve":github||gitlab,"verdicts":review},
        "reviewers":{"request":github||gitlab||forgejo,"listCandidates":github||gitlab||forgejo,"searchCandidates":true},
        "edit":{"changeRequest":true,"comment":github,"maintainerEdits":github},
        "stacks":github,"stackActions":github,"stackAutoMerge":github,"labels":github||gitlab||forgejo,"checksAlwaysReport":github})
}
fn base(route: &Route, n: u64) -> Value {
    json!({"projectId":route.project["id"],"projectTitle":route.project["title"],"workspaceRoot":route.api.cwd,
        "provider":route.api.remote.provider,"host":route.api.remote.host,"repository":route.api.remote.repo,
        "number":n,"observedAt":observed()})
}
fn count(v: &Value, key: &str) -> u64 {
    v[key]
        .as_u64()
        .or_else(|| s(v, key).parse().ok())
        .unwrap_or(0)
}
fn state(v: &Value) -> &'static str {
    if flag(v, "merged") || v["mergedAt"].is_string() || v["merged_at"].is_string() {
        return "merged";
    }
    match s(v, "state").to_lowercase().as_str() {
        "merged" => "merged",
        "closed" | "declined" | "superseded" => "closed",
        _ => "open",
    }
}

fn token(s: &str) -> String {
    s.to_lowercase().replace('_', "-")
}
fn safe_sha(v: &str) -> Result<&str> {
    ensure!(
        matches!(v.len(), 40 | 64) && v.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid commit ID"
    );
    Ok(v)
}
fn summary(route: &Route, n: u64) -> Result<Value> {
    if route.is("github") {
        let data = route
            .api
            .document(
                "PullRequestSummary",
                json!({"number":n,"stacks":route.api.remote.host=="github.com"}),
            )
            .or_else(|_| {
                route
                    .api
                    .document("PullRequestSummary", json!({"number":n,"stacks":false}))
            })?;
        let v = &data["repository"]["pullRequest"];
        ensure!(v["number"] == n, "Unknown pull request");
        listing::github_row(route, v, "")
    } else {
        listing::other_row(route, &route.api.repo(&route.path(n))?, "")
    }
}

fn checked_subject(api: &Api, n: u64, subject: &str, keys: &[&str]) -> Result<()> {
    let data = api.document(
        "PullRequestSubject",
        json!({"number":n,"subjectId":subject}),
    )?;
    let id = required(&data["repository"]["pullRequest"], "id")?;
    ensure!(
        data["node"]["id"] == subject && keys.iter().any(|k| data["node"][*k]["id"] == id),
        "This object is not part of the selected pull request"
    );
    Ok(())
}
fn changed_head(input: &Value, sha: &str) -> Result<()> {
    if let Some(expected) = first(input, &["expectedHeadSha"]) {
        ensure!(
            expected.eq_ignore_ascii_case(sha),
            "The pull request head changed. Review the latest commit before continuing."
        );
    }
    Ok(())
}
fn ref_key(route: &Route, n: u64) -> String {
    format!(
        "{}/{}/{n}",
        route.api.remote.host,
        route.api.remote.repo.to_lowercase()
    )
}

impl Host {
    pub(super) fn pull_request(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "pullRequests.list" => return self.pr_list(input),
            "pullRequests.listStats" => return self.pr_stats(input),
            "pullRequests.filterOptions" => return self.pr_options(input),
            "pullRequests.routingIdentity" => {
                let host = required(input, "host")?;
                let mut routes = self.routes(input)?;
                if let Some(route) = routes.pop() {
                    return route.identity();
                }
                let provider = client::provider(host).context("Unknown source control host")?;
                let remote = client::Remote::standard(provider, "user/account", Some(host))?;
                let api = Api::new(self, &self.roots.project, remote)?;
                return Route {
                    project: Value::Null,
                    api,
                }
                .identity();
            }
            "pullRequests.reportState" | "pullRequests.invalidate" => {
                let reference = &input["reference"];
                if method == "pullRequests.reportState" {
                    let route = self.route(reference)?;
                    let n = positive(&reference["number"])?;
                    self.database.put("pr-states", &ref_key(&route, n), input)?;
                    self.report_pr(&route, n, input)?;
                }
                self.refresh_pr(reference, "invalidate")?;
                return Ok(Value::Null);
            }
            "pullRequests.subscribeRefreshes" => return self.pr_refresh(input),
            "pullRequests.subscribeLinkedThreadRefreshes" => {
                return Ok(json!(*self.database.changes.borrow()));
            }
            _ => {}
        }
        let route = self.route(input)?;
        ensure!(
            is_supported(&route),
            "Pull requests unavailable for this source control provider"
        );
        let n = positive(&input["number"])?;
        let api = &route.api;
        match method {
            "pullRequests.routing" => route.identity(),
            "pullRequests.detail" => reads::detail(&route, n),
            "pullRequests.checks" => {
                let detail = reads::detail(&route, n)?;
                Ok(picked(
                    &detail,
                    &["state", "checks", "observedAt", "workflowApprovalsRequired"],
                ))
            }
            "pullRequests.preview" => reads::preview(&route, n),
            "pullRequests.summary" => summary(&route, n),
            "pullRequests.activity" => activity::load(&route, n),
            "pullRequests.threadComments" => activity::thread_comments(&route, n, input),
            "pullRequests.stack" => stack::load(&route, n),
            "pullRequests.labelCandidates" | "pullRequests.reviewerCandidates" => {
                listing::candidates(&route, n, input, method)
            }
            "pullRequests.changeBreakdown" => files::breakdown(&route, n),
            "pullRequests.diffFileContents" => files::contents(&route, n, input),
            "pullRequests.reviewGuide" | "pullRequests.generateReviewGuide" => self.pr_guide(
                &route,
                n,
                input,
                method == "pullRequests.generateReviewGuide",
            ),
            "pullRequests.filesViewed" => self.viewed(&route, n),
            _ => {
                let result = match method {
                    "pullRequests.setFilesViewed" => self.set_viewed(&route, n, input)?,
                    "pullRequests.runAction" => actions::run(&route, n, input)?,
                    "pullRequests.setReaction" => super::issues::reaction(api, n, input, true)?,
                    "pullRequests.comment"
                    | "pullRequests.update"
                    | "pullRequests.updateComment"
                    | "pullRequests.requestReviewers"
                    | "pullRequests.setLabels"
                    | "pullRequests.setThreadResolution"
                    | "pullRequests.replyToThread"
                    | "pullRequests.submitReview" => actions::write(&route, n, input, method)?,
                    _ => bail!("Unknown pull request operation"),
                };
                self.refresh_pr(input, "mutation")?;
                Ok(result)
            }
        }
    }
    pub(crate) fn refresh_pr(&self, reference: &Value, reason: &str) -> Result<()> {
        self.database.edit_records(|db| {
            let prev = records::read(db, "pr-refresh", "latest")?.unwrap_or_default();
            let mut event = json!({"revision":count(&prev,"revision")+1,"reason":reason});
            if reference["number"].is_number() {
                event["scope"]["reference"] =
                    picked(reference, &["projectId", "repository", "host", "number"]);
            }
            records::put(db, "pr-refresh", "latest", &event)
        })
    }
    fn pr_refresh(&self, input: &Value) -> Result<Value> {
        let event = self
            .database
            .record("pr-refresh", "latest")?
            .unwrap_or_else(|| json!({"revision":0}));
        if flag(input, "scoped") {
            Ok(event)
        } else {
            Ok(event["revision"].clone())
        }
    }
}
