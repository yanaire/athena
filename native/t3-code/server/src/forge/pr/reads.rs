use super::*;

pub(super) fn preview(route: &Route, n: u64) -> Result<Value> {
    if !route.is("github") {
        return summary(route, n);
    }
    let response = route
        .api
        .document("PullRequestPreview", json!({"number":n}))?;
    let row = &response["repository"]["pullRequest"];
    ensure!(row["number"] == n, "No matching pull request");
    let mut result = base(route, n);
    result["state"] = json!(state(row));
    result["isDraft"] = json!(flag(row, "isDraft"));
    result["author"] = actor(&row["author"]);
    for k in ["createdAt", "url", "title"] {
        result[k] = json!(required(row, k)?);
    }
    Ok(result)
}

fn check(v: &Value) -> Option<Value> {
    let name = first(v, &["name", "context"])?;
    let status = match first(v, &["conclusion", "state", "status"])
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "success" | "successful" | "passed" => "success",
        "failure" | "failed" | "error" | "timed_out" | "startup_failure" => "failure",
        "action_required" | "manual" => "action-required",
        "neutral" => "neutral",
        "cancelled" | "canceled" => "cancelled",
        "skipped" | "stale" => "skipped",
        _ => "pending",
    };
    let mut result = json!({"name":name,"status":status,"description":first(v,&["description"]),
        "url":first(v,&["detailsUrl","targetUrl","web_url","target_url"])});
    if let Some(value) = v["isRequired"].as_bool() {
        result["required"] = json!(value);
    }
    Some(result)
}
fn contexts(pr: &Value) -> &Value {
    &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]
}

fn checks(api: &Api, n: u64, pr: &Value) -> Result<Vec<Value>> {
    let mut page = contexts(pr).clone();
    let mut results = std::collections::BTreeMap::new();
    for _ in 0..20 {
        for item in nodes(&page) {
            if let Some(row) = check(item) {
                let key = (
                    s(&item["checkSuite"]["workflowRun"]["workflow"], "id").to_owned(),
                    s(&row, "name").to_owned(),
                );
                let date = first(item, &["completedAt", "startedAt", "createdAt"])
                    .unwrap_or("")
                    .to_owned();
                if results
                    .get(&key)
                    .is_none_or(|(old, _): &(String, Value)| old <= &date)
                {
                    results.insert(key, (date, row));
                }
            }
        }
        let after = more(&page);
        if after.is_null() {
            break;
        }
        let data = api.document(
            "PullRequestCheckContexts",
            json!({"number":n,"after":after,"required":true}),
        )?;
        let next = &data["repository"]["pullRequest"];
        ensure!(
            pr["headRefOid"] == next["headRefOid"],
            "The pull request was updated while checking CI"
        );
        page = contexts(next).clone();
    }
    Ok(results.into_values().map(|(_, row)| row).collect())
}

pub(super) fn approvals(api: &Api, head: &str) -> Result<Vec<u64>> {
    let mut runs = vec![];
    let response = api.repo(&format!(
        "actions/runs?event=pull_request&status=action_required&head_sha={}&per_page=100",
        safe_sha(head)?
    ))?;
    for run in list(&response, "workflow_runs") {
        if run["head_sha"] == head
            && run["event"] == "pull_request"
            && run["conclusion"] == "action_required"
        {
            runs.push(positive(&run["id"])?);
        }
    }
    Ok(runs)
}

fn permissions(
    cap: &Value,
    row: &Value,
    authorized: bool,
    write: bool,
    edit: bool,
    own: bool,
) -> Value {
    let open = row["state"] == "open";
    let actions = list(cap, "actions")
        .iter()
        .filter(|a| match a.as_str().unwrap_or_default() {
            "merge" => open && write && !flag(row, "isDraft"),
            "ready" => open && edit && flag(row, "isDraft"),
            "draft" => open && edit && !flag(row, "isDraft"),
            "close" => open && edit,
            "reopen" => row["state"] == "closed" && edit,
            "delete-branch" => !open && write,
            "enable-auto-merge" => open && write && !flag(row, "autoMergeEnabled"),
            "disable-auto-merge" => open && write && flag(row, "autoMergeEnabled"),
            "revert" => row["state"] == "merged" && write,
            "update-branch" | "approve-workflows" => open && write,
            _ => false,
        })
        .collect::<Vec<_>>();
    let verdicts = list(&cap["review"], "verdicts")
        .iter()
        .filter(|v| authorized && (**v == "comment" || open && !own))
        .collect::<Vec<_>>();
    json!({"actions":actions,"comment":authorized,"resolve":edit&&flag(&cap["review"],"resolve"),"verdicts":verdicts,
        "requestReviewers":open&&edit&&flag(&cap["reviewers"],"request"),"labels":write&&flag(cap,"labels"),"editChangeRequest":edit,
        "updateMethods":cap["updateMethods"],"maintainerEdits":own&&flag(&cap["edit"],"maintainerEdits"),"stackRebase":write})
}

pub(super) fn detail(route: &Route, n: u64) -> Result<Value> {
    let api = &route.api;
    let viewer = route
        .identity()
        .ok()
        .and_then(|v| first(&v, &["viewer"]).map(str::to_owned));
    let mut cap = caps(route);
    let mut item;
    let write;
    let own;
    let edit;
    if route.is("github") {
        let vars = json!({"number":n,"headRef":format!("refs/pull/{n}/head"),"required":true,"requestedReviewers":100,"mergeQueue":true});
        let data = api.document("PullRequestCore", vars.clone()).or_else(|_| {
            let mut vars = vars;
            vars["mergeQueue"] = json!(false);
            vars["required"] = json!(false);
            vars["requestedReviewers"] = json!(10);
            api.document("PullRequestCore", vars)
        })?;
        let repo = &data["repository"];
        let pr = &repo["pullRequest"];
        ensure!(pr["number"] == n, "No matching pull request");
        item = listing::github_row(route, pr, viewer.as_deref().unwrap_or(""))?;
        write = matches!(s(repo, "viewerPermission"), "ADMIN" | "MAINTAIN" | "WRITE");
        own = flag(pr, "viewerDidAuthor")
            || viewer
                .as_deref()
                .is_some_and(|v| pr["author"]["login"] == v);
        edit = flag(pr, "viewerCanUpdate") || write;
        item["body"] = json!(s(pr, "body"));
        item["reviewers"] = Value::Array(listing::reviewers(pr));
        item["checks"] = Value::Array(checks(api, n, pr)?);
        item["mergeCapabilities"] = json!({"merge":flag(repo,"mergeCommitAllowed"),"squash":flag(repo,"squashMergeAllowed"),"rebase":flag(repo,"rebaseMergeAllowed")});
        item["autoMergeEnabled"] = json!(pr["autoMergeRequest"].is_object());
        if let Some(method) = first(&pr["autoMergeRequest"], &["mergeMethod"]) {
            item["autoMergeMethod"] = json!(token(method));
        }
        if let Some(head) = first(&pr["headRepository"], &["nameWithOwner"]) {
            item["headRepositoryNameWithOwner"] = json!(head);
        }
        if let Some(sha) = first(&pr["mergeCommit"], &["oid"]) {
            item["mergeCommitSha"] = json!(sha);
        }
        if pr["mergedBy"].is_object() {
            item["mergedBy"] = actor(&pr["mergedBy"]);
        }
        if let Some(value) = pr["maintainerCanModify"].as_bool() {
            item["maintainerCanModify"] = json!(value);
        }
        if let Some(behind) = pr["baseRef"]["compare"]["behindBy"].as_u64() {
            item["behindBy"] = json!(behind);
            item["baseComparison"] = json!(if behind > 0 { "behind" } else { "up-to-date" });
        } else {
            item["baseComparison"] = json!("unknown");
        }
        if let Some(removed) = nodes(&pr["mergeQueueRemovals"])
            .last()
            .filter(|v| v["id"].is_string())
        {
            item["mergeQueueRemoval"] = json!({"id":removed["id"],"removedAt":removed["createdAt"],"reason":first(removed,&["reason"])});
        }
        if list(&item, "checks")
            .iter()
            .any(|c| c["status"] == "action-required")
            && let Ok(items) = approvals(api, s(&item, "headSha"))
        {
            item["workflowApprovalsRequired"] = json!(items.len());
        }
        if !flag(repo, "autoMergeAllowed") && !flag(&item, "autoMergeEnabled") {
            cap["actions"]
                .as_array_mut()
                .unwrap()
                .retain(|v| v != "enable-auto-merge" && v != "disable-auto-merge");
        }
    } else {
        let result = api.repo(&route.path(n))?;
        item = listing::other_row(route, &result, viewer.as_deref().unwrap_or(""))?;
        own = viewer
            .as_deref()
            .is_some_and(|v| item["author"]["login"] == v);
        let access = api.repo("").unwrap_or_default();
        write = flag(&access["permissions"], "push")
            || count(&access["permissions"]["project_access"], "access_level") >= 30
            || count(&access["permissions"]["group_access"], "access_level") >= 30;
        edit = own || write;
        item["mergeCapabilities"] = json!({"merge":true,"squash":true,"rebase":route.is("forgejo"),"fast-forward":route.is("gitlab")});
        let checks = if let Some(sha) = first(&item, &["headSha"]) {
            let path = if route.is("gitlab") {
                format!("repository/commits/{}/statuses", escape(sha))
            } else if route.is("bitbucket") {
                format!("commit/{}/statuses", escape(sha))
            } else {
                format!("commits/{}/status", escape(sha))
            };
            let data = api.repo(&path).unwrap_or_default();
            let values = if data.is_array() {
                arr(&data)
            } else if route.is("bitbucket") {
                list(&data, "values")
            } else {
                list(&data, "statuses")
            };
            values.iter().filter_map(check).collect()
        } else {
            vec![]
        };
        item["checks"] = Value::Array(checks);
    }
    item["viewerPermissions"] = permissions(&cap, &item, viewer.is_some(), write, edit, own);
    item["capabilities"] = cap;
    item["viewer"] = json!(viewer);
    Ok(item)
}

impl Host {
    pub(super) fn report_pr(&self, route: &Route, n: u64, report: &Value) -> Result<()> {
        ensure!(
            matches!(s(report, "state"), "open" | "closed" | "merged"),
            "Invalid pull request state"
        );
        let reference =
            json!({"number":n,"repository":route.api.remote.repo,"host":route.api.remote.host});
        let threads = self.linked_threads(&reference, false)?;
        let ids = list(&threads, "threads");
        if ids.is_empty() {
            return Ok(());
        }
        self.database.transaction(|db, _| {
            for thread in ids {
                let mut p = crate::db::Projection::load(db, required(thread, "id")?)?;
                let mut changed = false;
                for link in p.0["thread"]["pullRequests"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    if !same_ref(link, &reference, false) || !link["snapshot"].is_object() {
                        continue;
                    }
                    link["snapshot"]["state"] = report["state"].clone();
                    if let Some(draft) = report["isDraft"].as_bool() {
                        link["snapshot"]["isDraft"] = json!(draft);
                    }
                    link["snapshot"]["syncedAt"] = json!(now());
                    changed = true;
                }
                if changed {
                    p.save(db)?;
                }
            }
            Ok(())
        })
    }
}
