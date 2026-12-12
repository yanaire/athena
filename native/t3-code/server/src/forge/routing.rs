use super::client::{self, Api, Remote};
use super::*;

/// Resolve a reference against the project's actual checkout(s). The client
/// can't change the destination of an authenticated request with a host field.
pub(super) struct Route {
    pub project: Value,
    pub api: Api,
}

impl Route {
    pub fn is(&self, provider: &str) -> bool {
        self.api.remote.provider == provider
    }
    pub fn identity(&self) -> Result<Value> {
        let api = &self.api;
        let profile = api.get("user")?;
        let viewer = first(&profile, &["login", "username", "nickname"])
            .context("Account is not signed in")?;
        let account = identifier(&profile["id"]).unwrap_or_else(|| viewer.to_owned());
        Ok(
            json!({"accountId":format!("{}:{}:{}",api.remote.provider,api.remote.host,account),
            "provider":api.remote.provider,"viewer":viewer,"host":api.remote.host,
            "projectTitle":self.project["title"],"workspaceRoot":self.api.cwd}),
        )
    }
    pub fn path(&self, n: u64) -> String {
        if self.is("gitlab") {
            format!("merge_requests/{n}")
        } else if self.is("bitbucket") {
            format!("pullrequests/{n}")
        } else {
            format!("pulls/{n}")
        }
    }
    pub fn check_identity(&self, input: &Value) -> Result<()> {
        if let Some(expected) = input["expectedAccountId"].as_str() {
            ensure!(
                self.identity()?["accountId"] == expected,
                "Source control account changed. Refresh this pull request first."
            );
        }
        Ok(())
    }
}

pub(super) fn first<'a>(data: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|k| data[*k].as_str())
        .find(|v| !v.trim().is_empty())
}

pub(super) fn identifier(v: &Value) -> Option<String> {
    match v {
        Value::String(t) if !t.is_empty() => Some(t.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub(super) fn positive(v: &Value) -> Result<u64> {
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
        .context("Expected a positive number")
}

pub(super) fn actor(data: &Value) -> Value {
    let Some(login) = first(
        data,
        &[
            "login",
            "username",
            "nickname",
            "displayName",
            "display_name",
            "name",
            "accountId",
        ],
    ) else {
        return Value::Null;
    };
    json!({"login":login,"name":first(data,&["name","displayName","display_name"]),
        "avatarUrl":first(data,&["avatar_url","avatarUrl"]).or_else(||data["avatarUrls"]["48x48"].as_str()),
        "isBot":flag(data,"bot")||s(data,"type").eq_ignore_ascii_case("bot")||login.ends_with("[bot]")})
}

pub(super) fn label(data: &Value) -> Option<Value> {
    let name = data
        .as_str()
        .or_else(|| first(data, &["name", "title"]))?
        .trim();
    if name.is_empty() {
        return None;
    }
    let color = s(data, "color").trim_start_matches('#');
    Some(
        json!({"name":name,"color":(color.len()==6&&color.bytes().all(|b|b.is_ascii_hexdigit())).then_some(color),
        "description":first(data,&["description"])}),
    )
}

pub(super) fn matches_query(item: &Value, keys: &[&str], query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || keys
            .iter()
            .any(|k| s(item, k).to_lowercase().contains(&query))
}
pub(super) fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(super) fn strings<'a>(v: &'a Value, k: &str) -> Vec<&'a str> {
    list(v, k).iter().filter_map(Value::as_str).collect()
}
pub(super) fn picked(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|k| v.get(*k).map(|x| ((*k).into(), x.clone())))
            .collect(),
    )
}
pub(super) fn project_matches(v: &Value, input: &Value) -> bool {
    let pid = &v["id"];
    (!input["projectId"].is_string() || pid == &input["projectId"])
        && (!input["projectIds"].is_array() || list(input, "projectIds").contains(pid))
        && !list(input, "excludeProjectIds").contains(pid)
        && v["archivedAt"].is_null()
}

impl Host {
    pub(super) fn routes_for(&self, project: &Value, input: &Value) -> Result<Vec<Route>> {
        let root = self.project_root(project)?;
        let mut dirs = vec![root];
        dirs.extend(
            self.folders(project)
                .unwrap_or_default()
                .into_iter()
                .filter(|r| r["state"] == "git")
                .map(|r| PathBuf::from(s(&r, "path"))),
        );
        let mut routes = Vec::<Route>::new();
        let target = first(input, &["repository", "scope"]);
        for dir in dirs {
            let git = Repo::new(&dir);
            let Ok(remotes) = git.run(&["remote"]) else {
                continue;
            };
            let mut names = remotes
                .lines()
                .filter(|n| !n.starts_with('-'))
                .collect::<Vec<_>>();
            names.sort_by_key(|n| *n != "origin");
            for name in names {
                let Ok(url) = git.run(&["remote", "get-url", name]) else {
                    continue;
                };
                let Ok(remote) = Remote::parse(&url) else {
                    continue;
                };
                if input["host"]
                    .as_str()
                    .is_some_and(|h| !h.eq_ignore_ascii_case(&remote.host))
                    || target.is_some_and(|t| !t.eq_ignore_ascii_case(&remote.repo))
                    || input["tracker"]
                        .as_str()
                        .is_some_and(|k| k != remote.provider)
                {
                    continue;
                }
                if !routes.iter().any(|r| r.api.remote == remote) {
                    routes.push(Route {
                        project: project.clone(),
                        api: Api::new(self, &dir, remote)?,
                    });
                }
                break;
            }
        }
        Ok(routes)
    }

    pub(super) fn route(&self, input: &Value) -> Result<Route> {
        let project = self.project(required(input, "projectId")?)?;
        let route = self
            .routes_for(&project, input)?
            .into_iter()
            .next()
            .context("No matching repository remote in this project")?;
        route.check_identity(input)?;
        Ok(route)
    }
    pub(super) fn routes(&self, input: &Value) -> Result<Vec<Route>> {
        let mut routes = Vec::new();
        for project in list(&self.database.shell(false)?, "projects")
            .iter()
            .filter(|p| project_matches(p, input))
        {
            routes.extend(self.routes_for(project, input).unwrap_or_default());
        }
        Ok(routes)
    }
    pub(super) fn linked_threads(&self, input: &Value, issue: bool) -> Result<Value> {
        let mut out = Vec::new();
        for archived in [false, true] {
            for thread in list(&self.database.shell(archived)?, "threads") {
                if list(thread, if issue { "issues" } else { "pullRequests" })
                    .iter()
                    .any(|link| same_ref(link, input, issue))
                {
                    out.push(json!({"id":thread["id"],"projectId":thread["projectId"],"title":thread["title"],"archivedAt":thread["archivedAt"],
                        "settled":!thread["settledAt"].is_null()||thread["settledOverride"]=="settled"}));
                }
            }
        }
        Ok(json!({"threads":out}))
    }
}
pub(super) fn same_ref(link: &Value, v: &Value, issue: bool) -> bool {
    let host = s(v, "host");
    (host.is_empty() || s(link, "host").eq_ignore_ascii_case(host))
        && if issue {
            link["tracker"] == v["tracker"]
                && s(link, "scope").eq_ignore_ascii_case(s(v, "scope"))
                && link["key"] == v["key"]
        } else {
            s(link, "repository").eq_ignore_ascii_case(s(v, "repository"))
                && link["number"] == v["number"]
        }
}

fn check_url(link: &Value) -> Result<()> {
    let url = url::Url::parse(required(link, "url")?)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "Invalid link"
    );
    Ok(())
}

/// Links are part of the command transaction, including their watch guard.
pub(crate) fn update_links(t: &mut Value, kind: &str, input: &Value) -> Result<()> {
    if kind == "thread.metadata.update" {
        let Some(value) = input.get("linkedPullRequest") else {
            return Ok(());
        };
        t["linkedPullRequest"] = value.clone();
        if value.is_null() {
            t["pullRequests"] = json!([]);
            return Ok(());
        }
        let mut link = value.clone();
        let url = url::Url::parse(required(value, "url")?)?;
        link["host"] = json!(url.host_str().context("Missing host")?);
        link["source"] = json!("manual");
        return update_links(t, "thread.pull-request.link", &link);
    }
    let issue = kind.starts_with("thread.issue.");
    let field = if issue { "issues" } else { "pullRequests" };
    let mut links = list(t, field).to_vec();
    let host = required(input, "host")?.to_lowercase();
    client::validate_host(&host)?;
    if issue {
        for k in ["tracker", "scope", "key"] {
            required(input, k)?;
        }
    } else {
        client::validate_repo(required(input, "repository")?)?;
        positive(&input["number"])?;
    }
    let pos = links.iter().position(|l| same_ref(l, input, issue));
    if kind.ends_with(".unlink") {
        if let Some(i) = pos {
            links.remove(i);
        }
    } else if kind == "thread.pull-request-link.sync" {
        if let Some(i) = pos {
            let snapshot = &input["snapshot"];
            for k in ["state", "title", "headBranch", "baseBranch", "syncedAt"] {
                required(snapshot, k)?;
            }
            ensure!(
                matches!(s(snapshot, "state"), "open" | "closed" | "merged"),
                "Invalid pull request state"
            );
            if s(&links[i]["snapshot"], "syncedAt") <= s(snapshot, "syncedAt") {
                links[i]["snapshot"] = snapshot.clone();
                links[i]["stack"] = input["stack"].clone();
                if input["url"].is_string() {
                    check_url(input)?;
                    links[i]["url"] = input["url"].clone();
                }
            }
        }
    } else {
        let watch = kind == "thread.pull-request.watch";
        let v = if watch { &input["link"] } else { input };
        if pos.is_none() && watch && !flag(input, "watching") {
            return Ok(());
        }
        let mut link = pos
            .map(|i| links.remove(i))
            .unwrap_or_else(|| json!({"linkedAt":now(),"host":host}));
        if !watch || pos.is_none() {
            check_url(v)?;
            let source = required(v, "source")?;
            ensure!(
                matches!(source, "agent" | "manual")
                    || (!issue && matches!(source, "created" | "stack" | "stack-dismissed")),
                "Unknown link source"
            );
            link["source"] = json!(source);
            link["url"] = v["url"].clone();
            if issue {
                for key in [
                    "tracker",
                    "scope",
                    "key",
                    "projectId",
                    "displayKey",
                    "title",
                ] {
                    link[key] = json!(required(input, key)?);
                }
            } else {
                link["repository"] = input["repository"].clone();
                link["number"] = json!(positive(&input["number"])?);
                if let Some(url) = first(v, &["repositoryWebUrl"]) {
                    link["repositoryWebUrl"] = json!(url);
                }
                if pos.is_none() {
                    link["snapshot"] = Value::Null;
                    link["stack"] = Value::Null;
                }
            }
        }
        if watch {
            if flag(input, "watching") {
                if link["watch"].is_null() {
                    if let Some(expected) = input.get("expectedEndedWatch") {
                        ensure!(
                            expected == &link["endedWatch"]["startedAt"],
                            "A more recent watch has already ended"
                        );
                    }
                    let at = now();
                    link["watch"] = json!({"startedAt":at,"headSha":null,"failedChecks":[],"passed":false,"passedChecks":[],
                        "remarksThrough":at,"remarkIds":[],"conflicting":false,"wakes":0,"awaitingBaseline":"all","checksPending":flag(input,"checksPending")});
                }
                if input["until"] == "merged" {
                    link["watch"]["until"] = json!("merged");
                }
                if input["until"] == "checks" {
                    link["watch"].as_object_mut().unwrap().remove("until");
                }
            } else if let Some(stopped) = link.as_object_mut().unwrap().remove("watch") {
                link["endedWatch"] = stopped;
            }
        }
        links.insert(pos.unwrap_or(0), link);
    }
    if !issue
        && t["linkedPullRequest"].is_object()
        && !links
            .iter()
            .any(|l| same_ref(l, &t["linkedPullRequest"], false))
    {
        t["linkedPullRequest"] = Value::Null;
    }
    t[field] = Value::Array(links);
    Ok(())
}
