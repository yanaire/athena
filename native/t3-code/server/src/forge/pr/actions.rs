use super::*;

fn node(api: &Api, n: u64) -> Result<String> {
    let data = api.document("PullRequestNodeId", json!({"number":n}))?;
    Ok(required(&data["repository"]["pullRequest"], "id")?.into())
}
fn github_delete(api: &Api, n: u64, input: &Value) -> Result<()> {
    let data = api.document("PullRequestBranchToDelete", json!({"number":n}))?;
    let branch = &data["repository"]["pullRequest"];
    ensure!(
        matches!(s(branch, "state"), "MERGED" | "CLOSED"),
        "Cannot delete a branch for an open pull request"
    );
    let head = required(branch, "headRefName")?;
    let sha = safe_sha(required(branch, "headRefOid")?)?;
    changed_head(input, sha)?;
    let repo = required(&branch["headRepository"], "id")?;
    let name = format!("refs/heads/{head}");
    let source = api.document(
        "PullRequestSourceBranch",
        json!({"repositoryId":repo,"ref":name}),
    )?;
    let default = required(&source["node"]["defaultBranchRef"], "name")?;
    ensure!(
        head != default && head != s(branch, "baseRefName"),
        "Cannot delete the default or base branch"
    );
    ensure!(
        source["node"]["ref"]["target"]["oid"] == sha,
        "Source branch has new commits"
    );
    let other = api.document("PullRequestHeads", json!({"head":head,"after":null}))?;
    let open = &other["repository"]["pullRequests"];
    ensure!(
        nodes(open).is_empty() && more(open).is_null(),
        "Another open request uses this branch"
    );
    api.document(
        "DeletePullRequestBranch",
        json!({"input":{"repositoryId":repo,
        "refUpdates":[{"name":name,"beforeOid":sha,"afterOid":"0".repeat(sha.len())}]}}),
    )?;
    Ok(())
}
fn action_github(
    route: &Route,
    n: u64,
    input: &Value,
    action: &str,
    method: &str,
) -> Result<Value> {
    let api = &route.api;
    if input["stackNumber"].is_number() {
        stack::run(route, n, input, method)?;
        return Ok(Value::Null);
    }
    if action == "delete-branch" {
        github_delete(api, n, input)?;
        return Ok(Value::Null);
    }
    let data = api.document(
        "PullRequestActionState",
        json!({"number":n,"headRef":format!("refs/pull/{n}/head")}),
    )?;
    let target = &data["repository"]["pullRequest"];
    let id = required(target, "id")?;
    let head = safe_sha(required(target, "headRefOid")?)?;
    changed_head(input, head)?;
    let mut args = json!({"pullRequestId":id});
    let op = match action {
        "merge" | "enable-auto-merge" => {
            let method = match method {
                "squash" => "SQUASH",
                "rebase" => "REBASE",
                "merge" => "MERGE",
                _ => bail!("Invalid merge method for GitHub"),
            };
            args =
                json!({"input":{"pullRequestId":id,"expectedHeadOid":head,"mergeMethod":method}});
            if action == "merge" && flag(target, "isMergeQueueEnabled") {
                let result=api.graphql("mutation T3Enqueue($input:EnqueuePullRequestInput!){enqueuePullRequest(input:$input){mergeQueueEntry{id}}}",
                    json!({"input":{"pullRequestId":id,"expectedHeadOid":head}}))?;
                required(&result["enqueuePullRequest"]["mergeQueueEntry"], "id")?;
                return Ok(Value::Null);
            }
            if action == "merge" {
                "MergePullRequest"
            } else {
                "EnablePullRequestAutoMerge"
            }
        }
        "disable-auto-merge" => "DisablePullRequestAutoMerge",
        "ready" => "MarkPullRequestReadyForReview",
        "draft" => "ConvertPullRequestToDraft",
        "update-branch" => {
            let strategy = match first(input, &["updateMethod"]).unwrap_or("merge") {
                "rebase" => "REBASE",
                "merge" => "MERGE",
                _ => bail!("Invalid branch update method"),
            };
            args["expectedHeadOid"] = json!(head);
            args["updateMethod"] = json!(strategy);
            "UpdatePullRequestBranch"
        }
        "close" => "ClosePullRequest",
        "reopen" => "ReopenPullRequest",
        "revert" => "RevertPullRequest",
        "approve-workflows" => {
            let runs = reads::approvals(api, head)?;
            ensure!(
                !runs.is_empty(),
                "No workflow runs awaiting approval for this commit"
            );
            for run in runs {
                api.change("POST", &format!("actions/runs/{run}/approve"), &json!({}))?;
            }
            return Ok(Value::Null);
        }
        _ => bail!("Unsupported GitHub action"),
    };
    let data = api.document(op, args)?;
    if let Some(result) = data
        .as_object()
        .and_then(|v| v.values().next())
        .map(|v| &v["pullRequest"])
        .filter(|p| p["number"] == n)
    {
        let mut item = listing::github_row(route, result, "")?;
        item["autoMergeEnabled"] = json!(result["autoMergeRequest"].is_object());
        if let Some(method) = first(&result["autoMergeRequest"], &["mergeMethod"]) {
            item["autoMergeMethod"] = json!(token(method));
        }
        return Ok(item);
    }
    Ok(Value::Null)
}

pub(super) fn run(route: &Route, n: u64, input: &Value) -> Result<Value> {
    let action = required(input, "action")?;
    let method = first(input, &["mergeMethod"]).unwrap_or("merge");
    ensure!(
        list(&caps(route), "actions").iter().any(|a| a == action),
        "Unsupported action"
    );
    ensure!(
        list(&caps(route), "mergeMethods")
            .iter()
            .any(|v| v == method),
        "Unsupported merge method"
    );
    let result = if route.is("github") {
        action_github(route, n, input, action, method)?
    } else {
        ensure!(
            !input["stackNumber"].is_number(),
            "This host does not support stacks"
        );
        let api = &route.api;
        let path = route.path(n);
        let raw = api.repo(&path)?;
        let row = listing::other_row(route, &raw, "")?;
        let sha = required(&row, "headSha")?;
        changed_head(input, sha)?;
        let close = action == "close";
        match (api.remote.provider.as_str(), action) {
            ("gitlab", "merge") => {
                api.change(
                    "PUT",
                    &format!("{path}/merge"),
                    &json!({"sha":sha,"squash":method=="squash"}),
                )?;
            }
            ("gitlab", "update-branch") => {
                api.change("PUT", &format!("{path}/rebase"), &json!({}))?;
            }
            ("gitlab", "close" | "reopen") => {
                api.change(
                    "PUT",
                    &path,
                    &json!({"state_event":if close{"close"}else{"reopen"}}),
                )?;
            }
            ("bitbucket", "merge") => {
                api.change("POST",&format!("{path}/merge"),&json!({"merge_strategy":if method=="merge"{"merge_commit"}else if method=="fast-forward"{"fast_forward"}else{"squash"}}))?;
            }
            ("bitbucket", "close" | "reopen") => {
                api.change(
                    "POST",
                    &format!("{path}/{}", if close { "decline" } else { "reopen" }),
                    &json!({}),
                )?;
            }
            ("forgejo", "merge") => {
                api.change(
                    "POST",
                    &format!("{path}/merge"),
                    &json!({"Do":method,"head_commit_id":sha}),
                )?;
            }
            ("forgejo", "close" | "reopen") => {
                api.change(
                    "PATCH",
                    &path,
                    &json!({"state":if close{"closed"}else{"open"}}),
                )?;
            }
            _ => bail!("Unsupported pull request action"),
        }
        Value::Null
    };
    if !flag(input, "replyWithSummary") {
        return Ok(Value::Null);
    }
    if result.is_object() {
        return Ok(result);
    }
    // Never replay a successful mutation when a follow-up read fails.
    Ok(summary(route, n).unwrap_or_default())
}

fn position(v: &Value) -> Result<(&'static str, u64)> {
    match required(v, "kind")? {
        "deleted" => Ok(("LEFT", positive(&v["oldLine"])?)),
        "added" => Ok(("RIGHT", positive(&v["newLine"])?)),
        "context" if v["side"] == "left" => Ok(("LEFT", positive(&v["oldLine"])?)),
        "context" if v["side"] == "right" => Ok(("RIGHT", positive(&v["newLine"])?)),
        _ => bail!("Invalid review comment position"),
    }
}
fn inline(v: &Value, forgejo: bool) -> Result<Value> {
    let path = required(v, "path")?;
    crate::files::relative(path)?;
    let (side, line) = position(&v["position"])?;
    let mut row = json!({"path":path,"body":required(v,"body")?});
    if forgejo {
        ensure!(
            !v["startPosition"].is_object(),
            "This host does not support line ranges"
        );
        row[if side == "LEFT" {
            "old_position"
        } else {
            "new_position"
        }] = json!(line);
    } else {
        row["side"] = json!(side);
        row["line"] = json!(line);
        if v["startPosition"].is_object() {
            let (start_side, start) = position(&v["startPosition"])?;
            ensure!(
                start_side == side && start <= line,
                "Select a continuous range on one side of the diff"
            );
            if start < line {
                row["start_side"] = json!(side);
                row["start_line"] = json!(start);
            }
        }
    }
    Ok(row)
}

fn review(route: &Route, n: u64, input: &Value) -> Result<()> {
    let api = &route.api;
    let verdict = required(input, "verdict")?;
    let event = match verdict {
        "comment" => "COMMENT",
        "approve" => "APPROVE",
        "request-changes" => "REQUEST_CHANGES",
        _ => bail!("Invalid review verdict"),
    };
    let body = s(input, "body");
    let comments = list(input, "comments")
        .iter()
        .map(|v| inline(v, route.is("forgejo")))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        verdict != "comment" || !body.trim().is_empty() || !comments.is_empty(),
        "Write a comment first"
    );
    ensure!(
        verdict != "request-changes" || !body.trim().is_empty(),
        "Explain the requested changes"
    );
    let path = route.path(n);
    let raw = api.repo(&path)?;
    let head = first(&raw["head"], &["sha"])
        .or_else(|| first(&raw, &["sha"]))
        .or_else(|| first(&raw["source"]["commit"], &["hash"]))
        .context("Missing pull request head")?;
    changed_head(input, head)?;
    if route.is("github") || route.is("forgejo") {
        api.change(
            "POST",
            &format!("{path}/reviews"),
            &json!({"event":event,"body":body,"comments":comments,"commit_id":head}),
        )?;
    } else {
        ensure!(
            comments.is_empty() && verdict != "request-changes",
            "Inline reviews unavailable for this host"
        );
        if !body.trim().is_empty() {
            comment(route, n, body)?;
        }
        if verdict == "approve" {
            api.change("POST", &format!("{path}/approve"), &json!({"sha":head}))?;
        }
    }
    Ok(())
}
fn comment(route: &Route, n: u64, body: &str) -> Result<()> {
    let api = &route.api;
    match api.remote.provider.as_str() {
        "github" => {
            api.document("AddComment", json!({"subjectId":node(api,n)?,"body":body}))?;
        }
        "gitlab" => {
            api.change(
                "POST",
                &format!("merge_requests/{n}/notes"),
                &json!({"body":body}),
            )?;
        }
        "bitbucket" => {
            api.change(
                "POST",
                &format!("pullrequests/{n}/comments"),
                &json!({"content":{"raw":body}}),
            )?;
        }
        "forgejo" => {
            api.change(
                "POST",
                &format!("issues/{n}/comments"),
                &json!({"body":body}),
            )?;
        }
        _ => bail!("No comment API for this host"),
    }
    Ok(())
}
fn labels(route: &Route, n: u64, input: &Value) -> Result<()> {
    let api = &route.api;
    let values = strings(input, "labels");
    ensure!(
        !values.is_empty() && values.len() <= 100,
        "Select at least one label"
    );
    let add = flag(input, "applied");
    if route.is("gitlab") {
        ensure!(
            !values.iter().any(|s| s.contains(',')),
            "GitLab labels cannot contain a comma"
        );
        let key = if add { "add_labels" } else { "remove_labels" };
        let mut body = json!({});
        body[key] = json!(values.join(","));
        api.change("PUT", &route.path(n), &body)?;
    } else if route.is("github") || route.is("forgejo") {
        let path = format!("issues/{n}/labels");
        let mut labels = json!(values);
        if route.is("forgejo") {
            let all = api.repo("labels?limit=100")?;
            labels = Value::Array(
                values
                    .iter()
                    .map(|name| {
                        let row = arr(&all)
                            .iter()
                            .find(|v| v["name"] == *name)
                            .context("Unknown label")?;
                        Ok(json!(positive(&row["id"])?))
                    })
                    .collect::<Result<_>>()?,
            );
        }
        if add {
            api.change("POST", &path, &json!({"labels":labels}))?;
        } else {
            for name in arr(&labels) {
                let key = identifier(name).context("Invalid label")?;
                api.request(
                    "DELETE",
                    &api.remote.api(&format!("{path}/{}", escape(&key))),
                    None,
                )?;
            }
        }
    } else {
        bail!("Labels unavailable for this host");
    }
    Ok(())
}
fn reviewers(route: &Route, n: u64, input: &Value) -> Result<()> {
    let api = &route.api;
    let mut teams = vec![];
    let mut users = vec![];
    for entry in list(input, "reviewers") {
        let id = required(entry, "id")?;
        match required(entry, "kind")? {
            "user" => users.push(id),
            "team" => teams.push(id),
            _ => bail!("Unknown reviewer kind"),
        }
    }
    let request = flag(input, "requested");
    let path = route.path(n);
    ensure!(!users.is_empty() || !teams.is_empty(), "Select reviewers");
    if route.is("github") || route.is("forgejo") {
        let path = format!("{path}/requested_reviewers");
        api.change(
            if request { "POST" } else { "DELETE" },
            &path,
            &json!({"reviewers":users,"team_reviewers":teams}),
        )?;
    } else if route.is("gitlab") {
        ensure!(teams.is_empty(), "GitLab accepts individual reviewers");
        let data = api.repo(&path)?;
        let mut ids = list(&data, "reviewers")
            .iter()
            .map(|v| positive(&v["id"]))
            .collect::<Result<std::collections::BTreeSet<_>>>()?;
        for user in users {
            let id = user.parse::<u64>()?;
            if request {
                ids.insert(id);
            } else {
                ids.remove(&id);
            }
        }
        api.change("PUT", &path, &json!({"reviewer_ids":ids}))?;
    } else {
        bail!("Reviewer requests unavailable for this host");
    }
    Ok(())
}

pub(super) fn write(route: &Route, n: u64, input: &Value, method: &str) -> Result<Value> {
    let api = &route.api;
    match method {
        "pullRequests.comment" => comment(route, n, required(input, "body")?)?,
        "pullRequests.submitReview" => review(route, n, input)?,
        "pullRequests.setLabels" => labels(route, n, input)?,
        "pullRequests.requestReviewers" => reviewers(route, n, input)?,
        "pullRequests.update" => {
            let mut args = picked(input, &["title", "body", "maintainerCanModify"]);
            ensure!(
                args.as_object().is_some_and(|v| !v.is_empty()),
                "Nothing to edit"
            );
            if args["title"].is_string() {
                required(&args, "title")?;
            }
            if route.is("github") {
                args["pullRequestId"] = json!(node(api, n)?);
                api.document("UpdatePullRequest", args)?;
            } else {
                ensure!(
                    args.get("maintainerCanModify").is_none(),
                    "This host does not support maintainer edits"
                );
                if !route.is("forgejo")
                    && let Some(body) = args.as_object_mut().unwrap().remove("body")
                {
                    args["description"] = body;
                }
                api.change(
                    if route.is("forgejo") { "PATCH" } else { "PUT" },
                    &route.path(n),
                    &args,
                )?;
            }
        }
        "pullRequests.updateComment" => {
            let id = required(input, "commentId")?;
            let review = match required(input, "kind")? {
                "issue-comment" => false,
                "review-comment" => true,
                _ => bail!("Unknown comment kind"),
            };
            checked_subject(
                api,
                n,
                id,
                &[if review {
                    "reviewCommentPullRequest"
                } else {
                    "pullRequest"
                }],
            )?;
            api.document(
                if review {
                    "UpdateReviewComment"
                } else {
                    "UpdateIssueComment"
                },
                json!({"commentId":id,"body":required(input,"body")?}),
            )?;
        }
        "pullRequests.replyToThread" | "pullRequests.setThreadResolution" => {
            let id = required(input, "threadId")?;
            let resolve = method == "pullRequests.setThreadResolution";
            if route.is("github") {
                checked_subject(api, n, id, &["threadPullRequest"])?;
                let mut args = json!({"threadId":id});
                let op = if !resolve {
                    args["body"] = json!(required(input, "body")?);
                    "AddReviewThreadReply"
                } else if flag(input, "resolved") {
                    "ResolveReviewThread"
                } else {
                    "UnresolveReviewThread"
                };
                api.document(op, args)?;
            } else if route.is("gitlab") {
                let path = format!("merge_requests/{n}/discussions/{}", escape(id));
                if resolve {
                    api.change("PUT", &path, &json!({"resolved":flag(input,"resolved")}))?;
                } else {
                    api.change(
                        "POST",
                        &format!("{path}/notes"),
                        &json!({"body":required(input,"body")?}),
                    )?;
                }
            } else {
                bail!("Threads unavailable for this host");
            }
        }
        _ => bail!("Unknown review operation"),
    }
    Ok(Value::Null)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_ranges_respect_diff_sides() {
        let mut v = json!({"path":"src/lib.rs","body":"note","position":{"kind":"deleted","oldLine":4},"startPosition":{"kind":"context","side":"left","oldLine":2,"newLine":1}});
        let row = inline(&v, false).unwrap();
        assert_eq!(row["side"], "LEFT");
        assert_eq!(row["start_line"], 2);
        v["startPosition"]["side"] = json!("right");
        assert!(inline(&v, false).is_err());
        assert!(changed_head(&json!({"expectedHeadSha":"old"}), "new").is_err());
    }
}
