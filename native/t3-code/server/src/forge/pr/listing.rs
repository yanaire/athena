use super::*;

pub(super) fn github_row(route: &Route, v: &Value, viewer: &str) -> Result<Value> {
    let n = positive(&v["number"])?;
    let mut row = base(route, n);
    for k in ["title", "url", "updatedAt"] {
        row[k] = json!(required(v, k)?);
    }
    for k in ["createdAt", "closedAt", "mergedAt"] {
        row[k] = v[k].clone();
    }
    for k in ["additions", "deletions", "changedFiles"] {
        row[k] = json!(count(v, k));
    }
    row["author"] = actor(&v["author"]);
    row["headBranch"] = json!(required(v, "headRefName")?);
    row["baseBranch"] = json!(required(v, "baseRefName")?);
    if let Some(head) = first(v, &["headRefOid"]) {
        row["headSha"] = json!(head);
    }
    row["state"] = json!(state(v));
    row["isDraft"] = json!(flag(v, "isDraft"));
    row["mergeability"] = json!(match s(v, "mergeable") {
        "MERGEABLE" => "mergeable",
        "CONFLICTING" => "conflicting",
        _ => "unknown",
    });
    row["rebaseRequired"] = json!(v["mergeStateStatus"] == "BEHIND");
    row["viewerReviewRequested"] = json!(
        nodes(&v["reviewRequests"])
            .iter()
            .any(|r| !viewer.is_empty()
                && s(&r["requestedReviewer"], "login").eq_ignore_ascii_case(viewer))
    );
    row["labels"] = Value::Array(nodes(&v["labels"]).iter().filter_map(label).collect());
    row["reviewDecision"] = match s(v, "reviewDecision") {
        "APPROVED" | "CHANGES_REQUESTED" | "REVIEW_REQUIRED" => {
            json!(token(s(v, "reviewDecision")))
        }
        _ => {
            let latest = nodes(&v["latestReviews"])
                .iter()
                .filter(|r| !flag(r, "isMinimized"))
                .map(|r| s(r, "state"))
                .collect::<Vec<_>>();
            if latest.contains(&"CHANGES_REQUESTED") {
                json!("changes-requested")
            } else if latest.contains(&"APPROVED") {
                json!("approved")
            } else {
                Value::Null
            }
        }
    };
    row["checksState"] = match nodes(&v["commits"])
        .last()
        .and_then(|c| c["commit"]["statusCheckRollup"]["state"].as_str())
    {
        Some("SUCCESS") => json!("passing"),
        Some("FAILURE" | "ERROR") => json!("failing"),
        Some(_) => json!("pending"),
        _ => Value::Null,
    };
    if v["stack"]["number"].is_number() && v["stackEntry"]["position"].is_number() {
        row["stack"] = json!({"number":v["stack"]["number"],"position":v["stackEntry"]["position"],"size":v["stack"]["size"],"base":v["stack"]["baseRefName"]});
    }
    if let Some(vis) = first(&v["repository"], &["visibility"]) {
        row["visibility"] = json!(if vis == "PUBLIC" { "public" } else { "private" });
    }
    Ok(row)
}

pub(super) fn other_row(route: &Route, v: &Value, viewer: &str) -> Result<Value> {
    let number = ["iid", "number", "id"]
        .iter()
        .find_map(|k| positive(&v[*k]).ok())
        .context("Missing pull request number")?;
    let mut row = base(route, number);
    row["title"] = json!(required(v, "title")?);
    row["body"] = json!(first(v, &["body", "description"]).unwrap_or(""));
    row["url"] = json!(
        first(v, &["web_url", "html_url"])
            .or_else(|| first(&v["links"]["html"], &["href"]))
            .context("Missing request URL")?
    );
    row["author"] = actor(if v["user"].is_object() {
        &v["user"]
    } else {
        &v["author"]
    });
    row["state"] = json!(state(v));
    row["isDraft"] = json!(
        flag(v, "draft") || flag(v, "work_in_progress") || s(v, "title").starts_with("Draft:")
    );
    let branch = |direct: &str, side: &str, attr: &str| {
        first(v, &[direct])
            .or_else(|| first(&v[side], &["ref"]))
            .or_else(|| first(&v[attr]["branch"], &["name"]))
    };
    row["headBranch"] =
        json!(branch("source_branch", "head", "source").context("No source branch")?);
    row["baseBranch"] =
        json!(branch("target_branch", "base", "destination").context("No target branch")?);
    if let Some(head) = first(v, &["sha"])
        .or_else(|| first(&v["head"], &["sha"]))
        .or_else(|| first(&v["source"]["commit"], &["hash"]))
    {
        row["headSha"] = json!(head);
    }
    row["createdAt"] = json!(first(v, &["created_at", "created_on"]).context("No creation date")?);
    row["updatedAt"] = json!(first(v, &["updated_at", "updated_on"]).context("No update date")?);
    row["closedAt"] = v["closed_at"].clone();
    row["mergedAt"] = v["merged_at"].clone();
    for (k, src) in [
        ("additions", "additions"),
        ("deletions", "deletions"),
        ("changedFiles", "changed_files"),
    ] {
        row[k] = json!(count(v, src));
    }
    if v["changes_count"].is_string() {
        row["changedFiles"] = json!(count(v, "changes_count"));
    }
    row["mergeability"] = json!(if flag(v, "has_conflicts") || v["mergeable"] == false {
        "conflicting"
    } else if flag(v, "mergeable") || v["merge_status"] == "can_be_merged" {
        "mergeable"
    } else {
        "unknown"
    });
    row["rebaseRequired"] = json!(v["detailed_merge_status"] == "need_rebase");
    row["labels"] = Value::Array(list(v, "labels").iter().filter_map(label).collect());
    let reviewers = list(v, "reviewers")
        .iter()
        .chain(list(v, "requested_reviewers"))
        .map(actor)
        .filter(Value::is_object)
        .collect::<Vec<_>>();
    row["viewerReviewRequested"] = json!(reviewers.iter().any(|u| u["login"] == viewer));
    row["reviewers"] = Value::Array(reviewers);
    Ok(row)
}

fn matches(row: &Value, input: &Value, viewer: &str) -> bool {
    let f = &input["filters"];
    let author = s(&row["author"], "login");
    if input["state"] != "all" && row["state"] != input["state"] {
        return false;
    }
    if input["involvement"] == "authored" && !author.eq_ignore_ascii_case(viewer) {
        return false;
    }
    if input["involvement"] == "reviewing" && !flag(row, "viewerReviewRequested") {
        return false;
    }
    if f["draft"] == "only" && !flag(row, "isDraft") || f["draft"] == "hide" && flag(row, "isDraft")
    {
        return false;
    }
    if f["review"] == "none" {
        if !row["reviewDecision"].is_null() {
            return false;
        }
    } else if f["review"].is_string() && f["review"] != row["reviewDecision"] {
        return false;
    }
    if f["checks"].is_string() && f["checks"] != row["checksState"] {
        return false;
    }
    if f["author"]
        .as_str()
        .is_some_and(|v| !author.eq_ignore_ascii_case(v))
    {
        return false;
    }
    let has = |name: &Value| {
        list(row, "labels")
            .iter()
            .any(|label| s(label, "name").eq_ignore_ascii_case(name.as_str().unwrap_or("")))
    };
    if list(f, "excludedLabels").iter().any(has) {
        return false;
    }
    list(f, "labels")
        .iter()
        .all(|group| arr(group).iter().any(has))
}

fn page(
    route: &Route,
    input: &Value,
    cursor: &Value,
    limit: u64,
    viewer: &str,
) -> Result<(Vec<Value>, Value)> {
    let api = &route.api;
    let mut rows = vec![];
    let query = s(input, "query").trim();
    let next = if route.is("github") {
        let search = !query.is_empty()
            || matches!(s(input, "involvement"), "reviewing" | "authored")
            || input["filters"].is_object();
        let mut vars = json!({"first":limit,"after":cursor,"stats":true,"stacks":api.remote.host=="github.com"});
        let operation = if search {
            let mut q = format!("repo:{} is:pr sort:updated-desc", api.remote.repo);
            match s(input, "state") {
                "merged" => q.push_str(" is:merged"),
                "closed" => q.push_str(" is:closed is:unmerged"),
                "open" => q.push_str(" is:open"),
                _ => {}
            }
            match s(input, "involvement") {
                "reviewing" => q.push_str(" review-requested:@me"),
                "authored" => q.push_str(" author:@me"),
                _ => {}
            }
            if !query.is_empty() {
                if let Ok(n) = query.trim_start_matches('#').parse::<u64>() {
                    q.push_str(&format!(" {n}"));
                } else {
                    q.push_str(&format!(" \"{}\"", query.replace(['"', '\\', '\n'], " ")));
                }
            }
            let f = &input["filters"];
            match s(f, "draft") {
                "only" => q.push_str(" draft:true"),
                "hide" => q.push_str(" draft:false"),
                _ => {}
            }
            if let Some(author) = first(f, &["author"]) {
                q.push_str(&format!(" author:\"{}\"", author.replace('"', " ")));
            }
            for group in list(f, "labels") {
                let labels = arr(group)
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|v| format!("\"{}\"", v.replace('"', " ")))
                    .collect::<Vec<_>>();
                if !labels.is_empty() {
                    q.push_str(&format!(" label:{}", labels.join(",")));
                }
            }
            vars["q"] = json!(q);
            "PullRequestSearch"
        } else {
            vars["states"] = if input["state"] == "all" {
                Value::Null
            } else {
                json!([required(input, "state")?.to_uppercase()])
            };
            "PullRequestList"
        };
        let data = api.document(operation, vars.clone()).or_else(|e| {
            if !flag(&vars, "stacks") {
                return Err(e);
            }
            vars["stacks"] = json!(false);
            api.document(operation, vars)
        })?;
        let result = if search {
            &data["search"]
        } else {
            &data["repository"]["pullRequests"]
        };
        ensure!(result.is_object(), "Repository unavailable");
        for v in nodes(result).iter().filter(|v| v["number"].is_number()) {
            if !s(&v["repository"], "nameWithOwner").eq_ignore_ascii_case(&api.remote.repo) {
                continue;
            }
            let mut item = github_row(route, v, viewer)?;
            if input["involvement"] == "reviewing" {
                item["viewerReviewRequested"] = json!(true);
            }
            if matches(&item, input, viewer) {
                rows.push(item);
            }
        }
        more(result)
    } else {
        let page = positive(cursor).unwrap_or(1).min(1_000_000);
        let status = s(input, "state");
        let path = if route.is("gitlab") {
            let status = if status == "open" { "opened" } else { status };
            format!(
                "merge_requests?scope=all&state={}&order_by=updated_at&page={page}&per_page={limit}&search={}",
                escape(status),
                escape(query)
            )
        } else if route.is("bitbucket") {
            let state = match status {
                "open" => "OPEN",
                "closed" => "DECLINED",
                "merged" => "MERGED",
                _ => "OPEN&state=MERGED&state=DECLINED",
            };
            format!("pullrequests?state={state}&page={page}&pagelen={limit}")
        } else {
            let status = if status == "merged" { "closed" } else { status };
            format!(
                "pulls?state={}&sort=recentupdate&page={page}&limit={limit}",
                escape(status)
            )
        };
        let data = api.repo(&path)?;
        let result = if route.is("bitbucket") {
            list(&data, "values")
        } else {
            data.as_array().context("Missing review list")?
        };
        for v in result {
            let item = other_row(route, v, viewer)?;
            if matches(&item, input, viewer)
                && (query.is_empty()
                    || matches_query(&item, &["title", "body", "headBranch"], query)
                    || item["number"].as_u64()
                        == query.trim_start_matches(['#', '!']).parse::<u64>().ok())
            {
                rows.push(item);
            }
        }
        super::super::issues::next_cursor(page, result.len(), limit)
    };
    Ok((rows, next))
}

impl Host {
    pub(super) fn pr_list(&self, input: &Value) -> Result<Value> {
        let mut out = json!({"entries":[],"errors":[],"viewers":{},"providers":[],"nextCursors":{},"truncated":false});
        let mut groups = std::collections::BTreeMap::new();
        let mut entries = vec![];
        let limit = input["limit"].as_u64().unwrap_or(40).clamp(1, 100);
        for route in self.routes(input)?.into_iter().filter(is_supported) {
            let remote = &route.api.remote;
            let pid = required(&route.project, "id")?;
            let host = &remote.host;
            let group=groups.entry(host.clone()).or_insert_with(||json!({"host":host,"kind":remote.provider,"configured":true,
                "actions":caps(&route)["actions"],"projectCount":0,"projectIds":[],"detail":null,"searchesOnHost":route.is("github")||route.is("gitlab")}));
            if !list(group, "projectIds").contains(&route.project["id"]) {
                group["projectIds"].as_array_mut().unwrap().push(json!(pid));
                group["projectCount"] = json!(list(group, "projectIds").len());
            }
            let key = format!("{pid}:{host}:{}", remote.repo);
            if input["cursors"]
                .as_object()
                .is_some_and(|c| !c.is_empty() && !c.contains_key(&key))
            {
                continue;
            }
            let viewer = out["viewers"][host]
                .as_str()
                .map(str::to_owned)
                .or_else(|| route.identity().ok().map(|i| s(&i, "viewer").to_owned()))
                .unwrap_or_default();
            if !viewer.is_empty() {
                out["viewers"][host] = json!(viewer);
            }
            match page(&route, input, &input["cursors"][&key], limit, &viewer) {
                Ok((rows, cursor)) => {
                    entries.extend(rows);
                    if cursor.is_string() {
                        out["nextCursors"][&key] = cursor;
                        out["truncated"] = json!(true);
                    }
                }
                Err(e) => {
                    group["detail"] = json!(e.to_string());
                    out["errors"].as_array_mut().unwrap().push(json!({"projectId":pid,"projectTitle":route.project["title"],"message":e.to_string()}));
                }
            }
        }
        entries.sort_by(|a, b| s(b, "updatedAt").cmp(s(a, "updatedAt")));
        out["entries"] = Value::Array(entries);
        out["providers"] = Value::Array(groups.into_values().collect());
        Ok(out)
    }
    pub(super) fn pr_stats(&self, input: &Value) -> Result<Value> {
        let mut stats = vec![];
        ensure!(list(input, "refs").len() <= 100, "Too many pull requests");
        for reference in list(input, "refs") {
            let route = self.route(reference)?;
            let n = positive(&reference["number"])?;
            let source = if route.is("github") {
                route
                    .api
                    .document("PullRequestStats", json!({"number":n}))?["repository"]["pullRequest"]
                    .clone()
            } else {
                summary(&route, n)?
            };
            if source.is_object() {
                let mut row = picked(reference, &["projectId", "host", "repository", "number"]);
                row["additions"] = json!(count(&source, "additions"));
                row["deletions"] = json!(count(&source, "deletions"));
                stats.push(row);
            }
        }
        Ok(json!({"stats":stats}))
    }
}

fn requested(v: &Value) -> Vec<Value> {
    nodes(&v["reviewRequests"]).iter().filter_map(|r|{
        let obj=&r["requestedReviewer"];
        if let Some(slug)=first(obj,&["slug"]){
            Some(json!({"id":slug,"login":first(obj,&["combinedSlug","slug"])?,"name":first(obj,&["teamName"]),"avatarUrl":first(obj,&["teamAvatarUrl"]),"kind":"team","isRequested":true}))
        }else{let mut a=actor(obj);if a.is_null(){return None;}
            a["id"]=a["login"].clone();a["kind"]=json!("user");a["isRequested"]=json!(true);Some(a)}
    }).collect()
}
pub(super) fn reviewers(v: &Value) -> Vec<Value> {
    requested(v)
        .iter()
        .map(|r| picked(r, &["name", "login", "avatarUrl", "isBot"]))
        .collect()
}
pub(super) fn candidates(route: &Route, n: u64, input: &Value, method: &str) -> Result<Value> {
    let labels = method == "pullRequests.labelCandidates";
    let query = s(input, "query");
    let mut candidates = vec![];
    let truncated;
    if route.is("github") {
        let data = route.api.document(
            if labels {
                "LabelCandidates"
            } else {
                "ReviewerCandidates"
            },
            json!({"number":n,"query":input["query"]}),
        )?;
        let repo = &data["repository"];
        let pr = &repo["pullRequest"];
        ensure!(pr.is_object(), "No matching pull request");
        let connection = &repo[if labels { "labels" } else { "assignableUsers" }];
        truncated = flag(&connection["pageInfo"], "hasNextPage");
        if labels {
            for item in nodes(connection).iter().filter_map(label) {
                let mut choice = item;
                choice["isApplied"] = json!(
                    nodes(&pr["labels"])
                        .iter()
                        .any(|v| v["name"] == choice["name"])
                );
                candidates.push(choice);
            }
        } else {
            candidates.extend(
                requested(pr)
                    .into_iter()
                    .filter(|u| matches_query(u, &["login", "name"], query)),
            );
            for mut user in nodes(connection).iter().map(actor).filter(Value::is_object) {
                if user["login"] == pr["author"]["login"]
                    || candidates.iter().any(|v| v["login"] == user["login"])
                {
                    continue;
                }
                user["id"] = user["login"].clone();
                user["kind"] = json!("user");
                user["isRequested"] = json!(false);
                candidates.push(user);
            }
        }
    } else {
        let options = super::super::issues::candidates(route, query)?;
        let pr = summary(route, n)?;
        truncated = flag(&options, "truncated");
        if labels {
            for mut item in list(&options, "labels").iter().cloned() {
                item["isApplied"] = json!(
                    list(&pr, "labels")
                        .iter()
                        .any(|l| l["name"] == item["name"])
                );
                candidates.push(item);
            }
        } else {
            for mut item in list(&options, "assignees").iter().cloned() {
                item["kind"] = json!("user");
                item["isRequested"] = json!(
                    list(&pr, "reviewers")
                        .iter()
                        .any(|l| l["login"] == item["login"])
                );
                candidates.push(item);
            }
        }
    }
    Ok(json!({"candidates":candidates,"truncated":truncated}))
}
impl Host {
    pub(super) fn pr_options(&self, input: &Value) -> Result<Value> {
        let kind = required(input, "kind")?;
        let query = s(input, "query").trim();
        let mut values = std::collections::BTreeMap::new();
        let mut truncated = false;
        for route in self.routes(input)?.into_iter().filter(is_supported) {
            if route.is("github") {
                if kind == "references" {
                    let exact = query.trim_start_matches('#').parse::<u32>().ok();
                    let q = format!(
                        "repo:{} sort:updated-desc {}",
                        route.api.remote.repo,
                        query.replace(['"', '\\', ':'], " ")
                    );
                    let data = route.api.document(
                        "RepositoryReferences",
                        json!({"number":exact.unwrap_or(1),"exact":exact.is_some(),"q":q}),
                    )?;
                    let result = &data["search"];
                    truncated |= flag(&result["pageInfo"], "hasNextPage");
                    for row in std::iter::once(&data["repository"]["issueOrPullRequest"])
                        .chain(nodes(result))
                        .filter(|r| r["number"].is_number())
                    {
                        let n = positive(&row["number"])?;
                        let reference = format!("#{n}");
                        let status = token(
                            first(row, &["issueState", "pullRequestState"]).unwrap_or("open"),
                        );
                        values.insert(reference.clone(),json!({"reference":reference,"number":n,"state":status,
                            "title":row["title"],"kind":if row["__typename"]=="PullRequest"{"change-request"}else{"issue"}}));
                    }
                } else {
                    let labels = kind == "labels";
                    let data = route.api.document(
                        if labels {
                            "RepositoryLabels"
                        } else {
                            "RepositoryAuthors"
                        },
                        json!({"query":input["query"]}),
                    )?;
                    let result =
                        &data["repository"][if labels { "labels" } else { "mentionableUsers" }];
                    truncated |= flag(&result["pageInfo"], "hasNextPage");
                    for row in nodes(result) {
                        let item = if labels {
                            label(row).unwrap_or_default()
                        } else {
                            actor(row)
                        };
                        if let Some(name) = first(&item, &["login", "name"]) {
                            values.insert(name.to_lowercase(), item);
                        }
                    }
                }
            } else if kind == "references" {
                let (rows, next) = page(
                    &route,
                    &json!({"state":"all","query":query}),
                    &Value::Null,
                    30,
                    "",
                )?;
                truncated |= !next.is_null();
                for row in rows {
                    let reference = format!(
                        "{}{}",
                        if route.is("gitlab") { "!" } else { "#" },
                        row["number"]
                    );
                    values.insert(reference.clone(),json!({"reference":reference,"number":row["number"],"state":row["state"],"title":row["title"],"kind":"change-request"}));
                }
            } else {
                let result = super::super::issues::candidates(&route, query)?;
                truncated |= flag(&result, "truncated");
                for row in list(
                    &result,
                    if kind == "authors" {
                        "assignees"
                    } else {
                        "labels"
                    },
                ) {
                    if let Some(name) = first(row, &["login", "name"]) {
                        values.insert(name.to_lowercase(), row.clone());
                    }
                }
            }
        }
        let mut out = json!({"labels":[],"authors":[],"references":[],"truncated":truncated});
        ensure!(
            matches!(kind, "labels" | "references" | "authors"),
            "Unknown filter"
        );
        out[kind] = Value::Array(values.into_values().collect());
        Ok(out)
    }
}
