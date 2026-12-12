use super::*;
use crate::forge::documents::*;

fn github_state(v: &Value) -> Value {
    let plan = &v["status"];
    let raw = if plan.is_object() {
        &plan["category"]
    } else {
        v
    };
    let mut result = state(
        &json!({"state":s(raw,"state").to_lowercase(),"state_reason":s(raw,"stateReason").to_lowercase()}),
    );
    if let Some(name) = first(plan, &["name"]) {
        result["name"] = json!(name);
    }
    result
}
fn github_entry(route: &Route, issue: &Value) -> Result<Value> {
    let number = positive(&issue["number"])?;
    let key = number.to_string();
    let mut entry = scope(
        &route.project,
        "github",
        &route.api.remote.host,
        &route.api.remote.repo,
    );
    for k in ["title", "url", "createdAt", "updatedAt"] {
        entry[k] = json!(required(issue, k)?);
    }
    entry["closedAt"] = issue["closedAt"].clone();
    entry["projectTitle"] = route.project["title"].clone();
    entry["key"] = json!(key);
    entry["displayKey"] = json!(format!("#{number}"));
    entry["author"] = actor(&issue["author"]);
    entry["state"] = github_state(issue);
    entry["labels"] = Value::Array(nodes(&issue["labels"]).iter().filter_map(label).collect());
    entry["assignees"] = Value::Array(
        nodes(&issue["assignees"])
            .iter()
            .map(actor)
            .filter(|a| a.is_object())
            .collect(),
    );
    entry["commentCount"] = json!(issue["comments"]["totalCount"].as_u64().unwrap_or(0));
    Ok(entry)
}
fn with_status(api: &Api, query: &str, vars: Value) -> Result<Value> {
    if api.remote.host == "github.com" {
        match api.document(&format!("{query}WithStatus"), vars.clone()) {
            Ok(value) => return Ok(value),
            Err(e)
                if !e.to_string().contains("GitHub declined")
                    && !e.to_string().contains("Repository API") =>
            {
                return Err(e);
            }
            Err(_) => {}
        }
    }
    api.document(query, vars)
}
pub(super) fn github_search(
    route: &Route,
    input: &Value,
    cursor: &Value,
    limit: u64,
    viewer: &str,
) -> Result<(Vec<Value>, Value)> {
    let remote = &route.api.remote;
    let mut q = format!(
        "repo:{} is:issue sort:{}-desc",
        remote.repo,
        if input["sort"] == "created" {
            "created"
        } else {
            "updated"
        }
    );
    if matches!(s(input, "state"), "open" | "closed") {
        q.push_str(&format!(" is:{}", input["state"].as_str().unwrap()));
    }
    let mut qualify = |k: &str, v: &str| {
        if !v.is_empty() {
            q.push_str(&format!(" {k}:\"{}\"", v.replace(['"', '\\', '\n'], " ")));
        }
    };
    for name in strings(input, "labels") {
        qualify("label", name);
    }
    qualify("assignee", s(input, "assignee"));
    match s(input, "involvement") {
        "assigned" | "authored" | "mentioned" if viewer.is_empty() => {
            bail!("Sign in to filter issues by account")
        }
        "assigned" => qualify("assignee", viewer),
        "authored" => qualify("author", viewer),
        "mentioned" => qualify("mentions", viewer),
        _ => {}
    }
    let query = s(input, "query").trim();
    if !query.is_empty() {
        q.push_str(&format!(" \"{}\"", query.replace(['"', '\\', '\n'], " ")));
    }
    let found = with_status(
        &route.api,
        "IssueSearch",
        json!({"q":q,"rows":limit,"cursor":cursor}),
    )?;
    let connection = &found["search"];
    ensure!(connection.is_object(), "Missing search result");
    let prefix = format!("https://{}/{}/issues/", remote.host, remote.repo).to_lowercase();
    let entries = nodes(connection)
        .iter()
        .filter(|v| s(v, "url").to_lowercase().starts_with(&prefix))
        .map(|v| github_entry(route, v))
        .collect::<Result<Vec<_>>>()?;
    Ok((entries, more(connection)))
}

pub(super) fn set_planning_state(api: &Api, n: u64, input: &Value) -> Result<bool> {
    if api.remote.host != "github.com" {
        return Ok(false);
    }
    let Ok(data) = api.document("IssueStatuses", json!({"number":n})) else {
        return Ok(false);
    };
    let repo = &data["repository"];
    let statuses = nodes(&repo["planningStatuses"]);
    if statuses.is_empty() {
        return Ok(false);
    }
    let status = statuses
        .iter()
        .find(|v| s(v, "name").eq_ignore_ascii_case(s(input, "state")))
        .context("Unknown planning status")?;
    ensure!(
        flag(&repo["issue"], "viewerCanSetStatus"),
        "Cannot update planning status"
    );
    let node = api.document("IssueNodeId", json!({"number":n}))?;
    api.document(
        "SetIssueStatus",
        json!({"issueId":ref_id(&node["repository"]["issue"])?,"statusId":ref_id(status)?}),
    )?;
    Ok(true)
}

fn github_comments(connection: &Value) -> Value {
    Value::Array(nodes(connection).iter().filter_map(|v|Some(json!({"id":ref_id(v).ok()?,"author":actor(&v["author"]),
        "body":s(v,"body"),"createdAt":first(v,&["createdAt"])?,"url":first(v,&["url"]),"reactions":reactions(v)}))).collect())
}
fn pr_link(source: &Value, closes: bool) -> Option<Value> {
    Some(
        json!({"repository":first(&source["repository"],&["nameWithOwner"])?,"number":positive(&source["number"]).ok()?,
        "title":first(source,&["title"])?,"url":first(source,&["url"])?,"state":s(source,"state").to_lowercase(),
        "isDraft":flag(source,"isDraft"),"closesIssue":closes}),
    )
}
fn github_events(v: &Value) -> (Vec<Value>, Vec<Value>) {
    let mut prs = nodes(&v["closedByPullRequestsReferences"])
        .iter()
        .filter_map(|v| pr_link(v, true))
        .collect::<Vec<_>>();
    let events=nodes(&v["timelineItems"]).iter().filter_map(|item|{
        let kind=match s(item,"__typename"){
            "ClosedEvent"=>"closed","ReopenedEvent"=>"reopened","LabeledEvent"=>"labeled","UnlabeledEvent"=>"unlabeled",
            "AssignedEvent"=>"assigned","UnassignedEvent"=>"unassigned","RenamedTitleEvent"=>"renamed",
            "CrossReferencedEvent"=>"referenced",_=>return None
        };
        let detail=first(&item["label"],&["name"]).or_else(||first(item,&["currentTitle"])).or_else(||first(&item["assignee"],&["login","name"]));
        let mut event=json!({"id":ref_id(item).ok()?,"kind":kind,"actor":actor(&item["actor"]),
            "createdAt":first(item,&["createdAt"])?,"detail":detail});
        if kind=="referenced"{
            let source=&item["source"];
            let is_pr=source["__typename"]=="PullRequest";
            if is_pr&&!prs.iter().any(|p|p["url"]==source["url"]){prs.extend(pr_link(source,false));}
            event["reference"]=json!({"repository":first(&source["repository"],&["nameWithOwner"])?,"number":positive(&source["number"]).ok()?,
                "kind":if is_pr{"pull-request"}else{"issue"},"url":first(source,&["url"])?});
        }
        Some(event)
    }).collect();
    (events, prs)
}

fn github_detail(route: &Route, n: u64) -> Result<Value> {
    let response = with_status(&route.api, "IssueDetail", json!({"number":n}))?;
    let repo = &response["repository"];
    let v = &repo["issue"];
    let mut entry = github_entry(route, v)?;
    let write = matches!(
        s(repo, "viewerPermission"),
        "ADMIN" | "MAINTAIN" | "WRITE" | "TRIAGE"
    );
    let viewer = first(&response["viewer"], &["login"]);
    let mut rights = permissions(write, flag(v, "viewerCanUpdate"), viewer.is_some());
    rights["setState"] = json!(
        flag(v, "viewerCanClose") || flag(v, "viewerCanReopen") || flag(v, "viewerCanSetStatus")
    );
    entry["viewerPermissions"] = rights;
    entry["viewer"] = json!(viewer);
    entry["writable"] = json!(
        write
            || flag(v, "viewerCanUpdate")
            || flag(v, "viewerCanClose")
            || flag(v, "viewerCanReopen")
    );
    entry["capabilities"] = capabilities("github");
    let states = nodes(&repo["planningStatuses"])
        .iter()
        .filter(|v| v.is_object())
        .map(|v| github_state(&json!({"status":v})))
        .collect::<Vec<_>>();
    entry["states"] = if states.is_empty() {
        json!([
            state(&json!({})),
            state(&json!({"state":"closed","state_reason":"completed"})),
            state(&json!({"state":"closed","state_reason":"not_planned"})),
            state(&json!({"state":"closed","state_reason":"duplicate"}))
        ])
    } else {
        Value::Array(states)
    };
    entry["body"] = json!(s(v, "body"));
    entry["reactions"] = reactions(v);
    entry["comments"] = github_comments(&v["comments"]);
    entry["commentsCursor"] = earlier(&v["comments"]);
    let (events, prs) = github_events(v);
    entry["events"] = Value::Array(events);
    entry["linkedPullRequests"] = Value::Array(prs);
    Ok(entry)
}

pub(super) fn comments(route: &Route, n: u64, cursor: &Value) -> Result<Value> {
    if route.is("github") {
        let response = route
            .api
            .document("IssueComments", json!({"number":n,"cursor":cursor}))?;
        let v = &response["repository"]["issue"]["comments"];
        return Ok(json!({"comments":github_comments(v),"nextCursor":earlier(v)}));
    }
    let page = positive(cursor)?.min(1_000_000);
    let resource = if route.is("gitlab") {
        "notes"
    } else {
        "comments"
    };
    let reply = route.api.repo(&format!(
        "issues/{n}/{resource}?per_page=100&limit=100&page={page}&sort=desc"
    ))?;
    let mut rows = arr(&reply)
        .iter()
        .filter(|v| !flag(v, "system"))
        .filter_map(|v| {
            Some(json!({"id":ref_id(v).ok()?,
        "author":actor(if v["user"].is_object(){&v["user"]}else{&v["author"]}),
        "body":s(v,"body"),"createdAt":first(v,&["created_at"])?,"internal":flag(v,"internal"),
        "url":first(v,&["html_url","web_url"])}))
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| s(a, "createdAt").cmp(s(b, "createdAt")));
    Ok(json!({"comments":rows,"nextCursor":next_cursor(page,arr(&reply).len(),100)}))
}

pub(super) fn detail(route: &Route, n: u64) -> Result<Value> {
    if route.is("github") {
        return github_detail(route, n);
    }
    let v = route.api.repo(&format!("issues/{n}"))?;
    let mut detail = row(route, &v)?;
    let viewer = route.identity().unwrap_or_default();
    let write = viewer["viewer"].is_string();
    detail["writable"] = json!(write);
    detail["viewer"] = viewer["viewer"].clone();
    detail["body"] = json!(first(&v, &["body", "description"]).unwrap_or(""));
    detail["viewerPermissions"] = permissions(write, write, write && !flag(&v, "locked"));
    detail["capabilities"] = capabilities(&route.api.remote.provider);
    detail["states"] =
        json!([{"category":"open","name":"Open"},{"category":"closed","name":"Closed"}]);
    let page = comments(route, n, &json!(1)).unwrap_or_else(|_| {
        detail["commentsUnavailable"] = json!(true);
        json!({"comments":[]})
    });
    detail["comments"] = page["comments"].clone();
    detail["commentsCursor"] = page["nextCursor"].clone();
    detail["commentAudiences"] = json!(route.is("gitlab"));
    detail["events"] = json!([]);
    if route.is("gitlab") {
        let history = route
            .api
            .repo(&format!("issues/{n}/resource_state_events?per_page=100"))
            .unwrap_or_default();
        detail["events"]=Value::Array(arr(&history).iter().filter_map(|item|Some(json!({"id":ref_id(item).ok()?,
            "kind":if item["state"]=="closed"{"closed"}else{"reopened"},"actor":actor(&item["user"]),
            "createdAt":first(item,&["created_at"])?,"detail":null}))).collect());
    }
    detail["linkedPullRequests"] = json!([]);
    Ok(detail)
}
