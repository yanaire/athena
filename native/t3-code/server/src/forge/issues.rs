use super::*;
use super::{
    client::{Api, escape},
    routing::*,
    trackers::Tracker,
};

mod activity;
mod templates;

pub(super) fn capabilities(kind: &str) -> Value {
    let github = matches!(kind, "github" | "linear");
    json!({"create":true,"edit":true,"comment":true,"labels":true,"assignees":true,
        "reactions":github,"templates":github,"linkedPullRequests":github,
        "events":github||kind=="gitlab"||kind=="linear"||kind=="jira","search":true,"internalComments":kind=="gitlab"})
}
pub(super) fn permissions(write: bool, edit: bool, comment: bool) -> Value {
    json!({"setState":edit,"comment":comment,"edit":edit,"labels":write,"assignees":write})
}
pub(super) fn next_cursor(page: u64, count: usize, limit: u64) -> Value {
    json!((count >= limit as usize).then(|| (page + 1).to_string()))
}

fn state(v: &Value) -> Value {
    if v["state"] != "closed" {
        return json!({"category":"open","name":"Open"});
    }
    match s(v, "state_reason") {
        "completed" => json!({"category":"closed","name":"Completed","closeReason":"completed"}),
        "not_planned" => {
            json!({"category":"closed","name":"Not planned","closeReason":"not-planned"})
        }
        "duplicate" => json!({"category":"closed","name":"Duplicate","closeReason":"duplicate"}),
        _ => json!({"category":"closed","name":"Closed"}),
    }
}

fn row(route: &Route, v: &Value) -> Result<Value> {
    ensure!(
        v["pull_request"].is_null() && v["pullRequest"].is_null(),
        "This reference belongs to a pull request"
    );
    let n = positive(if v["iid"].is_null() {
        &v["number"]
    } else {
        &v["iid"]
    })?;
    let api = &route.api;
    let remote = &api.remote;
    let assignees = list(v, "assignees")
        .iter()
        .map(actor)
        .filter(|v| !v.is_null())
        .collect::<Vec<_>>();
    let labels = list(v, "labels")
        .iter()
        .filter_map(label)
        .collect::<Vec<_>>();
    let user = if v["user"].is_object() {
        &v["user"]
    } else {
        &v["author"]
    };
    Ok(
        json!({"tracker":remote.provider,"host":remote.host,"scope":remote.repo,"key":n.to_string(),
        "displayKey":format!("#{n}"),"title":required(v,"title")?,"url":first(v,&["html_url","web_url","url"]).context("Missing issue URL")?,
        "author":actor(user),"state":state(v),"createdAt":required(v,"created_at")?,"updatedAt":required(v,"updated_at")?,
        "closedAt":v["closed_at"],"assignees":assignees,"labels":labels,
        "commentCount":v["comments"].as_u64().or_else(||v["user_notes_count"].as_u64()).unwrap_or(0),
        "projectId":route.project["id"],"projectTitle":route.project["title"]}),
    )
}

fn scope(project: &Value, kind: &str, host: &str, key: &str) -> Value {
    json!({"projectId":project["id"],"tracker":kind,"host":host,"scope":key})
}

fn list_remote(
    route: &Route,
    input: &Value,
    cursor: &Value,
    limit: u64,
    viewer: &str,
) -> Result<(Vec<Value>, Value)> {
    if route.is("github") {
        return activity::github_search(route, input, cursor, limit, viewer);
    }
    let page = positive(cursor).unwrap_or(1).min(1_000_000);
    let gitlab = route.is("gitlab");
    let query = s(input, "query").trim();
    let order = if input["sort"] == "created" {
        "created"
    } else {
        "updated"
    };
    let state = match s(input, "state") {
        "open" if gitlab => "opened",
        "open" => "open",
        "closed" => "closed",
        _ => "all",
    };
    let labels = strings(input, "labels");
    let mut assignee = s(input, "assignee");
    let mut author = "";
    let mut mentioned = "";
    match s(input, "involvement") {
        "assigned" | "authored" | "mentioned" if viewer.is_empty() => {
            bail!("Sign in to filter issues by account")
        }
        "assigned" => assignee = viewer,
        "authored" => author = viewer,
        "mentioned" => mentioned = viewer,
        _ => {}
    }
    let (values, count) = {
        let mut path = format!("issues?state={state}&page={page}&per_page={limit}");
        if gitlab {
            path.push_str(&format!("&scope=all&order_by={order}_at&sort=desc"));
        } else {
            path.push_str(&format!("&sort={order}&direction=desc"));
        }
        if route.is("forgejo") {
            path.push_str(&format!("&type=issues&limit={limit}"));
        }
        for (k, v) in [
            (
                if gitlab {
                    "assignee_username"
                } else {
                    "assignee"
                },
                assignee,
            ),
            (if gitlab { "author_username" } else { "creator" }, author),
            ("mentioned", mentioned),
            ("labels", &labels.join(",")),
            (if gitlab { "search" } else { "q" }, query),
        ] {
            if !v.is_empty() {
                path.push_str(&format!("&{k}={}", escape(v)));
            }
        }
        let values = route.api.repo(&path)?;
        let values = values.as_array().context("Invalid issue list")?;
        (values.clone(), values.len())
    };
    let rows = values
        .iter()
        .filter(|v| v["pull_request"].is_null())
        .map(|v| row(route, v))
        .collect::<Result<Vec<_>>>()?;
    Ok((rows, next_cursor(page, count, limit)))
}

impl Host {
    pub(super) fn issue_list(&self, input: &Value) -> Result<Value> {
        let mut out = json!({"viewers":{},"trackers":[],"entries":[],"errors":[],"nextCursors":{},"scopes":[]});
        let mut groups = std::collections::BTreeMap::new();
        let mut entries = Vec::new();
        let limit = input["limit"].as_u64().unwrap_or(40).clamp(1, 100);
        let projects = self.database.shell(false)?;
        for project in list(&projects, "projects")
            .iter()
            .filter(|p| project_matches(p, input))
        {
            let pid = required(project, "id")?;
            let binding = self.database.record("issue-bindings", pid)?;
            let mut scopes = Vec::new();
            if let Some(binding) = &binding {
                let kind = s(binding, "tracker");
                let host = super::trackers::domain(kind)?;
                if input["host"].as_str().is_none_or(|h| h == host) {
                    for key in std::iter::once(s(binding, "scope"))
                        .chain(strings(binding, "additionalScopes"))
                    {
                        scopes.push((scope(project, kind, host, key), None))
                    }
                }
            }
            if let Ok(routes) = self.routes_for(project, input) {
                for route in routes {
                    let r = &route.api.remote;
                    if matches!(r.provider.as_str(), "github" | "gitlab" | "forgejo") {
                        scopes.push((scope(project, &r.provider, &r.host, &r.repo), Some(route)));
                    }
                }
            }
            for (reference, route) in scopes {
                let key = s(&reference, "scope");
                let kind = s(&reference, "tracker");
                let host = s(&reference, "host");
                let owner = format!("{kind}:{host}");
                let group=groups.entry(owner.clone()).or_insert_with(||json!({"tracker":kind,"host":host,"projectCount":0,"capabilities":capabilities(kind),"configured":true,"detail":null}));
                group["projectCount"] = json!(group["projectCount"].as_u64().unwrap_or(0) + 1);
                out["scopes"]
                    .as_array_mut()
                    .unwrap()
                    .push(reference.clone());
                let index = format!("{pid}:{owner}:{key}");
                if input["cursors"]
                    .as_object()
                    .is_some_and(|m| !m.is_empty() && !m.contains_key(&index))
                {
                    continue;
                }
                let cursor = &input["cursors"][&index];
                let read = || -> Result<(Vec<Value>, Value, String)> {
                    if let Some(route) = route {
                        let viewer = out["viewers"][host]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                route
                                    .identity()
                                    .ok()
                                    .map(|v| s(&v, "viewer").to_owned())
                                    .unwrap_or_default()
                            });
                        let (rows, next) = list_remote(&route, input, cursor, limit, &viewer)?;
                        Ok((rows, next, viewer))
                    } else {
                        let tracker = Tracker::load(self, &reference)?;
                        let (rows, next) = tracker.list(project, key, input, cursor, limit)?;
                        Ok((rows, next, s(&tracker.connection, "account").to_owned()))
                    }
                };
                match read() {
                    Ok((rows, next, viewer)) => {
                        entries.extend(rows);
                        if next.is_string() {
                            out["nextCursors"][&index] = next;
                        }
                        if !viewer.is_empty() {
                            out["viewers"][host] = json!(viewer);
                            out["viewers"][&owner] = json!(viewer);
                        }
                    }
                    Err(err) => {
                        group["detail"] = json!(err.to_string());
                        out["errors"].as_array_mut().unwrap().push(json!({"projectId":pid,"projectTitle":project["title"],"message":err.to_string()}));
                    }
                }
            }
        }
        let by = if input["sort"] == "created" {
            "createdAt"
        } else {
            "updatedAt"
        };
        entries.sort_by(|a, b| s(b, by).cmp(s(a, by)));
        out["entries"] = Value::Array(entries);
        out["trackers"] = Value::Array(groups.into_values().collect());
        Ok(out)
    }
    pub(super) fn issue_request(&self, method: &str, input: &Value) -> Result<Value> {
        if method == "issues.list" {
            return self.issue_list(input);
        }
        if matches!(s(input, "tracker"), "linear" | "jira") {
            let tracker = Tracker::load(self, input)?;
            return tracker.request(&self.project(required(input, "projectId")?)?, method, input);
        }
        let route = self.route(input)?;
        let api = &route.api;
        ensure!(
            matches!(
                api.remote.provider.as_str(),
                "github" | "gitlab" | "forgejo"
            ),
            "Unsupported issue tracker"
        );
        let gitlab = route.is("gitlab");
        match method {
            "issues.templates" => return templates::load(api),
            "issues.candidates" => return candidates(&route, s(input, "query")),
            "issues.create" => {
                required(input, "title")?;
                let body = fields(api, input)?;
                let v = api.change("POST", "issues", &body)?;
                let item = row(&route, &v)?;
                return Ok(picked(&item, &["key", "displayKey", "url"]));
            }
            _ => {}
        }
        let n = positive(&input["key"])?;
        let path = format!("issues/{n}");
        match method {
            "issues.detail" => return activity::detail(&route, n),
            "issues.comments" => return activity::comments(&route, n, &input["cursor"]),
            "issues.react" => return reaction(api, n, input, false),
            "issues.comment" => {
                let mut data = json!({"body":required(input,"body")?});
                ensure!(
                    input["audience"] != "internal" || gitlab,
                    "This tracker cannot post internal notes"
                );
                if gitlab {
                    data["internal"] = json!(input["audience"] == "internal");
                }
                api.change(
                    "POST",
                    &format!("{path}/{}", if gitlab { "notes" } else { "comments" }),
                    &data,
                )?;
            }
            "issues.update" | "issues.setState" => {
                let mut body = fields(api, input)?;
                if method == "issues.setState" {
                    if route.is("github") && activity::set_planning_state(api, n, input)? {
                        return Ok(Value::Null);
                    }
                    let state = required(input, "state")?.to_lowercase();
                    let open = match state.as_str() {
                        "open" | "reopen" | "opened" => true,
                        "closed" | "close" | "completed" | "not planned" | "not-planned"
                        | "duplicate" => false,
                        _ => bail!("Unknown issue state"),
                    };
                    if gitlab {
                        body["state_event"] = json!(if open { "reopen" } else { "close" });
                    } else {
                        body["state"] = json!(if open { "open" } else { "closed" });
                        if route.is("github") {
                            body["state_reason"] = json!(match state.as_str() {
                                "not-planned" | "not planned" => "not_planned",
                                "duplicate" => "duplicate",
                                _ if open => "reopened",
                                _ => "completed",
                            });
                        }
                    }
                }
                ensure!(
                    body.as_object().is_some_and(|v| !v.is_empty()),
                    "No fields to update"
                );
                api.change(if gitlab { "PUT" } else { "PATCH" }, &path, &body)?;
            }
            _ => bail!("Unknown issue operation"),
        }
        Ok(Value::Null)
    }
}

fn fields(api: &Api, input: &Value) -> Result<Value> {
    let mut body = picked(input, &["title", "body", "labels", "assignees"]);
    if api.remote.provider == "gitlab" {
        if let Some(text) = body.as_object_mut().unwrap().remove("body") {
            body["description"] = text;
        }
        if body.as_object_mut().unwrap().remove("labels").is_some() {
            body["labels"] = json!(strings(input, "labels").join(","));
        }
        if body.as_object_mut().unwrap().remove("assignees").is_some() {
            body["assignee_ids"] = Value::Array(
                strings(input, "assignees")
                    .into_iter()
                    .map(|v| {
                        if let Ok(n) = v.parse::<u64>() {
                            return Ok(json!(n));
                        }
                        let users = api.get(&format!("users?username={}", escape(v)))?;
                        let row = arr(&users)
                            .iter()
                            .find(|u| s(u, "username").eq_ignore_ascii_case(v))
                            .context("Assignee not found")?;
                        Ok(json!(positive(&row["id"])?))
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
    }
    if api.remote.provider == "forgejo" && body["labels"].is_array() {
        let labels = api.repo("labels?limit=100")?;
        body["labels"] = Value::Array(
            strings(input, "labels")
                .into_iter()
                .map(|v| {
                    let row = arr(&labels)
                        .iter()
                        .find(|l| s(l, "name") == v)
                        .context("Unknown label")?;
                    Ok(json!(positive(&row["id"])?))
                })
                .collect::<Result<Vec<_>>>()?,
        );
    }
    Ok(body)
}

pub(super) fn candidates(route: &Route, query: &str) -> Result<Value> {
    let api = &route.api;
    let labels = api.repo("labels?per_page=100")?;
    let users = api.repo(if route.is("gitlab") {
        "members/all?per_page=100"
    } else {
        "assignees?per_page=100"
    })?;
    let list = arr(&users)
        .iter()
        .filter_map(|u| {
            let mut a = actor(u);
            if !a.is_object() || !matches_query(&a, &["login", "name"], query) {
                return None;
            }
            a["id"] = if route.is("gitlab") {
                json!(identifier(&u["id"])?)
            } else {
                a["login"].clone()
            };
            Some(a)
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"labels":arr(&labels).iter().filter_map(label).collect::<Vec<_>>(),"assignees":list,
        "truncated":arr(&labels).len()>=100||arr(&users).len()>=100}),
    )
}

pub(super) fn reaction(api: &Api, n: u64, input: &Value, pr: bool) -> Result<Value> {
    ensure!(
        api.remote.provider == "github",
        "This host does not support reactions"
    );
    let (owner, name) = api
        .remote
        .repo
        .split_once('/')
        .context("Missing repository")?;
    let kind = if pr { "PullRequest" } else { "Issue" };
    let target = if pr { "pullRequest" } else { "issue" };
    let mut vars = json!({"owner":owner,"name":name,"number":n});
    let subject = if let Some(key) = input["subjectId"].as_str() {
        vars["subject"] = json!(key);
        let data=api.graphql("query T3ReactionTarget($subject:ID!){node(id:$subject){id ... on IssueComment{issue{number repository{nameWithOwner}}} ... on PullRequestReviewComment{pullRequest{number repository{nameWithOwner}}} ... on PullRequestReview{pullRequest{number repository{nameWithOwner}}}}}",json!({"subject":key}))?;
        let node = &data["node"];
        let parent = if node["issue"].is_object() {
            &node["issue"]
        } else {
            &node["pullRequest"]
        };
        ensure!(
            parent["number"] == n
                && s(&parent["repository"], "nameWithOwner").eq_ignore_ascii_case(&api.remote.repo),
            "Comment belongs to another issue or pull request"
        );
        required(node, "id")?.to_owned()
    } else {
        let q = format!(
            "query T3{kind}Subject($owner:String!,$name:String!,$number:Int!){{repository(owner:$owner,name:$name){{{target}(number:$number){{id}}}}}}"
        );
        let node = api.graphql(&q, vars)?;
        required(&node["repository"][target], "id")?.to_owned()
    };
    let content = match required(input, "content")? {
        "thumbs-up" => "THUMBS_UP",
        "thumbs-down" => "THUMBS_DOWN",
        "laugh" => "LAUGH",
        "hooray" => "HOORAY",
        "confused" => "CONFUSED",
        "heart" => "HEART",
        "rocket" => "ROCKET",
        "eyes" => "EYES",
        _ => bail!("Unknown reaction"),
    };
    let verb = if flag(input, "reacted") {
        "addReaction"
    } else {
        "removeReaction"
    };
    api.graphql(&format!("mutation T3Reaction($id:ID!,$content:ReactionContent!){{{verb}(input:{{subjectId:$id,content:$content}}){{subject{{id}}}}}}"),json!({"id":subject,"content":content}))?;
    Ok(Value::Null)
}
