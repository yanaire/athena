use super::*;

const EMOJI: &[(&str, &str, &str)] = &[
    ("thumbs-up", "👍", "+1"),
    ("thumbs-down", "👎", "-1"),
    ("laugh", "😄", "smile"),
    ("hooray", "🎉", "tada"),
    ("confused", "😕", "confused"),
    ("heart", "❤️", "heart"),
    ("rocket", "🚀", "rocket"),
    ("eyes", "👀", "eyes"),
];

fn status(v: &Value) -> Value {
    if matches!(s(v, "type"), "completed" | "canceled" | "duplicate") {
        json!({"category":"closed","name":v["name"],"closeReason":v["type"]})
    } else {
        json!({"category":"open","name":v["name"]})
    }
}

fn who(v: &Value, bot: &Value) -> Value {
    if v.is_object() {
        return actor(v);
    }
    let mut result = actor(bot);
    if result.is_object() {
        result["isBot"] = json!(true);
    }
    result
}

fn entry(project: &Value, key: &str, v: &Value) -> Result<Value> {
    ensure!(
        s(&v["team"], "key").eq_ignore_ascii_case(key),
        "Issue moved to a different team"
    );
    let mut row = summary(project, key, "linear", required(v, "identifier")?)?;
    for field in ["title", "url", "createdAt", "updatedAt"] {
        row[field] = json!(required(v, field)?);
    }
    row["closedAt"] = json!(first(v, &["completedAt", "canceledAt"]));
    row["author"] = who(&v["creator"], &v["botActor"]);
    row["state"] = status(&v["state"]);
    row["labels"] = Value::Array(nodes(&v["labels"]).iter().filter_map(label).collect());
    row["assignees"] = Value::Array(
        std::iter::once(actor(&v["assignee"]))
            .filter(Value::is_object)
            .collect(),
    );
    row["commentCount"] = json!(nodes(&v["comments"]).len());
    Ok(row)
}

fn reaction_groups(v: &Value, viewer: &str) -> Value {
    let mut groups = vec![];
    for (name, emoji, alias) in EMOJI {
        let users = list(v, "reactions")
            .iter()
            .filter(|x| x["emoji"] == *emoji || x["emoji"] == *alias)
            .filter_map(|x| first(&x["user"], &["displayName", "name"]))
            .collect::<Vec<_>>();
        if !users.is_empty() {
            groups.push(json!({"content":name,"count":users.len(),"viewerHasReacted":users.contains(&viewer),"actors":users}));
        }
    }
    Value::Array(groups)
}
fn page(v: &Value, viewer: &str) -> Value {
    let comments=nodes(v).iter().filter_map(|c|Some(json!({"id":ref_id(c).ok()?,"body":s(c,"body"),
        "createdAt":first(c,&["createdAt"])?,"url":first(c,&["url"]),"author":who(&c["user"],&c["botActor"]),
        "reactions":reaction_groups(c,viewer)}))).collect::<Vec<_>>();
    json!({"comments":comments,"nextCursor":more(v)})
}
fn events(v: &Value) -> Value {
    let mut result = vec![];
    for e in nodes(&v["history"]) {
        let mut add = |kind: &str, value: &str| {
            if !value.trim().is_empty() {
                result.push(json!({"id":format!("{}-{kind}-{}",s(e,"id"),result.len()),"kind":kind,
                    "actor":who(&e["actor"],&e["botActor"]),"createdAt":e["createdAt"],"detail":value}));
            }
        };
        add("state-changed", s(&e["toState"], "name"));
        add("assigned", s(&e["toAssignee"], "displayName"));
        add("unassigned", s(&e["fromAssignee"], "displayName"));
        add("renamed", s(e, "toTitle"));
        for l in list(e, "addedLabels") {
            add("labeled", s(l, "name"));
        }
        for l in list(e, "removedLabels") {
            add("unlabeled", s(l, "name"));
        }
    }
    Value::Array(result)
}
fn linked(v: &Value) -> Value {
    let mut result = vec![];
    for item in nodes(&v["attachments"]) {
        let url = s(item, "url");
        let Ok(parsed) = url::Url::parse(url) else {
            continue;
        };
        if parsed.scheme() != "https" {
            continue;
        }
        let path = parsed.path().trim_matches('/');
        let Some((repo, n)) = path
            .rsplit_once("/pull/")
            .or_else(|| path.rsplit_once("/-/merge_requests/"))
        else {
            continue;
        };
        let Ok(n) = n.parse::<u64>() else { continue };
        if n == 0 || client::validate_repo(repo).is_err() {
            continue;
        }
        let status = s(&item["metadata"], "status");
        result.push(json!({"repository":repo,"number":n,"url":url,"title":first(item,&["title"]).unwrap_or(url),
            "state":if matches!(status,"closed"|"merged"){status}else{"open"},"isDraft":status=="draft"||flag(&item["metadata"],"draft"),"closesIssue":false}));
    }
    Value::Array(result)
}

impl Tracker {
    fn gql(&self, query: &str, vars: Value) -> Result<Value> {
        let body = json!({"query":operation(query)?,"variables":vars});
        let reply = client::http()?
            .post("https://api.linear.app/graphql")
            .header("Authorization", &self.token)
            .json(&body)
            .send()
            .map_err(|_| anyhow!("Unable to reach Linear"))?;
        let data = client::decode(&client::content(reply, "Linear")?)?;
        ensure!(
            data["errors"].is_null() && data["data"].is_object(),
            "Linear rejected {query}. Check your account and team permissions."
        );
        Ok(data["data"].clone())
    }
    pub(super) fn probe_linear(&mut self) -> Result<()> {
        let data = self.gql("T3Viewer", json!({}))?;
        let account = &data["viewer"];
        self.connection["account"] = json!(
            first(account, &["displayName", "name", "email", "id"])
                .context("Linear account not found")?
        );
        if let Some(key) = first(&account["organization"], &["urlKey"]) {
            self.connection["workspace"] = json!(key);
        }
        self.connection["scopes"] = Value::Array(
            nodes(&data["teams"])
                .iter()
                .filter_map(|v| Some(json!({"key":first(v,&["key"])?,"name":first(v,&["name"])?})))
                .collect(),
        );
        Ok(())
    }
    pub(super) fn linear_list(
        &self,
        project: &Value,
        scope: &str,
        input: &Value,
        cursor: &Value,
        limit: u64,
    ) -> Result<(Vec<Value>, Value)> {
        let mut filter = json!({"team":{"key":{"eq":scope}}});
        let mut clauses = vec![];
        if input["state"] != "all" {
            let predicate = if input["state"] == "open" {
                "nin"
            } else {
                "in"
            };
            filter["state"]["type"][predicate] = json!(["completed", "canceled", "duplicate"]);
        }
        let account = &self.connection["account"];
        match s(input, "involvement") {
            "assigned" => filter["assignee"]["displayName"]["eq"] = account.clone(),
            "authored" => filter["creator"]["displayName"]["eq"] = account.clone(),
            "mentioned" => bail!("Linear cannot filter by mentions"),
            _ => {}
        }
        if let Some(name) = first(input, &["assignee"]) {
            clauses.push(json!({"assignee":{"displayName":{"eq":name}}}));
        }
        for name in strings(input, "labels") {
            clauses.push(json!({"labels":{"some":{"name":{"eq":name}}}}));
        }
        if !clauses.is_empty() {
            filter["and"] = Value::Array(clauses);
        }
        if let Some(q) = first(input, &["query"]) {
            let mut search = vec![
                json!({"title":{"containsIgnoreCase":q}}),
                json!({"description":{"containsIgnoreCase":q}}),
            ];
            if let Ok(n) = q.rsplit('-').next().unwrap_or("").parse::<u32>() {
                search.push(json!({"number":{"eq":n}}));
            }
            filter["or"] = Value::Array(search);
        }
        let data = self.gql(
            "T3Issues",
            json!({"first":limit,"after":cursor,"filter":filter,
            "orderBy":if input["sort"]=="created"{"createdAt"}else{"updatedAt"}}),
        )?;
        let items = &data["issues"];
        Ok((
            nodes(items)
                .iter()
                .map(|v| entry(project, scope, v))
                .collect::<Result<_>>()?,
            more(items),
        ))
    }
    pub(super) fn linear_request(
        &self,
        project: &Value,
        method: &str,
        input: &Value,
    ) -> Result<Value> {
        let scope = required(input, "scope")?;
        let key = s(input, "key").to_uppercase();
        let viewer = s(&self.connection, "account");
        if method == "issues.comments" {
            let data = self.gql(
                "T3Comments",
                json!({"id":key,"first":100,"after":required(input,"cursor")?}),
            )?;
            return Ok(page(&data["issue"]["comments"], viewer));
        }
        let issue = if matches!(
            method,
            "issues.create" | "issues.candidates" | "issues.templates"
        ) {
            Value::Null
        } else {
            ensure!(!key.is_empty(), "Missing issue key");
            let v = self.gql(
                "T3Issue",
                json!({"id":key,"comments":if method=="issues.detail"{100}else{1}}),
            )?;
            let row = &v["issue"];
            ensure!(
                s(row, "identifier").eq_ignore_ascii_case(&key)
                    && s(&row["team"], "key").eq_ignore_ascii_case(scope),
                "Issue moved to another team"
            );
            row.clone()
        };
        if method == "issues.detail" {
            let mut row = entry(project, scope, &issue)?;
            let mut states = nodes(&issue["team"]["states"]).to_vec();
            states.sort_by_key(|v| {
                (
                    [
                        "triage",
                        "backlog",
                        "unstarted",
                        "started",
                        "completed",
                        "canceled",
                        "duplicate",
                    ]
                    .iter()
                    .position(|k| k == &s(v, "type")),
                    v["position"].as_i64(),
                )
            });
            detail(
                &mut row,
                &self.connection,
                s(&issue, "description"),
                states.iter().map(status).collect(),
                page(&issue["comments"], viewer),
            );
            row["reactions"] = reaction_groups(&issue, viewer);
            row["events"] = events(&issue);
            row["linkedPullRequests"] = linked(&issue);
            return Ok(row);
        }
        if method == "issues.comment" {
            ensure!(
                input["audience"] != "internal",
                "Linear cannot post internal comments"
            );
            let result = self.gql(
                "T3CommentCreate",
                json!({"input":{"issueId":ref_id(&issue)?,"body":required(input,"body")?}}),
            )?;
            ensure!(
                flag(&result["commentCreate"], "success"),
                "Linear rejected the comment"
            );
            return Ok(Value::Null);
        }
        if method == "issues.react" {
            return self.linear_react(&issue, input);
        }
        let data = self.gql("T3Team", json!({"key":scope}))?;
        let team = nodes(&data["teams"])
            .first()
            .context("Team no longer available")?;
        let labels = nodes(&team["labels"])
            .iter()
            .chain(nodes(&data["issueLabels"]))
            .collect::<Vec<_>>();
        let users = nodes(&team["members"]);
        match method {
            "issues.candidates" => {
                let assignees = users
                    .iter()
                    .filter(|u| {
                        matches_query(u, &["name", "displayName", "email"], s(input, "query"))
                    })
                    .filter_map(|u| {
                        let mut a = actor(u);
                        if !a.is_object() {
                            return None;
                        }
                        a["id"] = json!(ref_id(u).ok()?);
                        Some(a)
                    })
                    .collect::<Vec<_>>();
                Ok(
                    json!({"labels":labels.iter().filter_map(|v|label(v)).collect::<Vec<_>>(),"assignees":assignees,
                    "truncated":([&team["labels"],&team["members"],&data["issueLabels"]].iter().any(|v|!more(v).is_null()))}),
                )
            }
            "issues.templates" => {
                let templates=nodes(&team["templates"]).iter().filter(|v|!flag(v,"hasFormFields")&&s(v,"type").eq_ignore_ascii_case("issue")).map(|v|{
                    let data=&v["templateData"];
                    json!({"key":v["id"],"name":v["name"],"about":s(v,"description"),"title":s(data,"title"),
                        "body":first(data,&["description"]).or_else(||first(v,&["content"])).unwrap_or(""),
                        "labels":labels.iter().filter(|l|list(data,"labelIds").contains(&l["id"])).map(|l|s(l,"name")).collect::<Vec<_>>(),"assignees":[]})
                }).collect::<Vec<_>>();
                Ok(json!({"templates":templates,"blankIssuesEnabled":true}))
            }
            "issues.create" | "issues.update" | "issues.setState" => {
                let mut changes = json!({});
                if input["title"].is_string() {
                    changes["title"] = json!(required(input, "title")?);
                }
                if input["body"].is_string() {
                    changes["description"] = input["body"].clone();
                }
                if input["labels"].is_array() {
                    changes["labelIds"] = Value::Array(
                        strings(input, "labels")
                            .into_iter()
                            .map(|name| {
                                let l = labels
                                    .iter()
                                    .find(|l| {
                                        s(l, "name").eq_ignore_ascii_case(name) || l["id"] == name
                                    })
                                    .context("Unknown Linear label")?;
                                Ok(l["id"].clone())
                            })
                            .collect::<Result<_>>()?,
                    );
                }
                if input["assignees"].is_array() {
                    let names = strings(input, "assignees");
                    ensure!(names.len() <= 1, "Linear allows one assignee");
                    changes["assigneeId"] = if let Some(name) = names.first() {
                        users
                            .iter()
                            .find(|u| {
                                ["displayName", "name", "email", "id"]
                                    .iter()
                                    .any(|k| s(u, k).eq_ignore_ascii_case(name))
                            })
                            .context("Unknown Linear user")?["id"]
                            .clone()
                    } else {
                        Value::Null
                    };
                }
                if method == "issues.setState" {
                    changes["stateId"] = nodes(&team["states"])
                        .iter()
                        .find(|v| s(v, "name").eq_ignore_ascii_case(s(input, "state")))
                        .context("Unknown workflow state")?["id"]
                        .clone();
                }
                if method == "issues.create" {
                    changes["teamId"] = team["id"].clone();
                    required(&changes, "title")?;
                    let created = self.gql("T3IssueCreate", json!({"input":changes}))?;
                    let row = &created["issueCreate"]["issue"];
                    let key = required(row, "identifier")?;
                    return Ok(json!({"key":key,"displayKey":key,"url":required(row,"url")?}));
                }
                let updated = self.gql(
                    "T3IssueUpdate",
                    json!({"id":ref_id(&issue)?,"input":changes}),
                )?;
                ensure!(
                    flag(&updated["issueUpdate"], "success"),
                    "Linear rejected this update"
                );
                Ok(Value::Null)
            }
            _ => bail!("Unknown Linear operation"),
        }
    }
    fn linear_react(&self, issue: &Value, input: &Value) -> Result<Value> {
        let (_, emoji, alias) = EMOJI
            .iter()
            .find(|(name, _, _)| input["content"] == *name)
            .context("Unknown reaction")?;
        let mut params = json!({"emoji":emoji});
        let subject = if let Some(comment) = first(input, &["subjectId"]) {
            let node = self.gql("T3CommentReactions", json!({"id":comment}))?;
            ensure!(
                node["comment"]["issue"]["id"] == issue["id"],
                "Comment belongs to another issue"
            );
            params["commentId"] = json!(comment);
            node["comment"].clone()
        } else {
            params["issueId"] = issue["id"].clone();
            issue.clone()
        };
        let existing = list(&subject, "reactions").iter().find(|v| {
            v["user"]["displayName"] == self.connection["account"]
                && (v["emoji"] == *emoji || v["emoji"] == *alias)
        });
        match (existing, flag(input, "reacted")) {
            (Some(v), false) => {
                let r = self.gql("T3ReactionDelete", json!({"id":ref_id(v)?}))?;
                ensure!(
                    flag(&r["reactionDelete"], "success"),
                    "Failed to remove reaction"
                );
            }
            (None, true) => {
                let r = self.gql("T3ReactionCreate", json!({"input":params}))?;
                ensure!(
                    flag(&r["reactionCreate"], "success"),
                    "Failed to add reaction"
                );
            }
            _ => {}
        }
        Ok(Value::Null)
    }
}
