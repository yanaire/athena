use super::*;
use reqwest::Method;
const FIELDS: &[&str] = &[
    "summary",
    "status",
    "created",
    "updated",
    "resolutiondate",
    "reporter",
    "assignee",
    "labels",
    "comment",
];

pub(super) fn credentials(v: &Value) -> Result<Value> {
    let site = required(v, "site")?
        .trim()
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_lowercase();
    client::validate_host(&site)?;
    ensure!(
        site.ends_with(".atlassian.net") && site.split('.').count() == 3,
        "Enter the Jira Cloud host as yourteam.atlassian.net"
    );
    let email = required(v, "email")?.trim();
    ensure!(
        email.contains('@') && !email.contains([':', '\n', '\r']),
        "Enter your Jira account email"
    );
    Ok(json!({"site":site,"email":email}))
}

fn adf(text: &str) -> Value {
    let rows = text
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                json!({"type":"paragraph"})
            } else {
                json!({"type":"paragraph","content":[{"type":"text","text":line}]})
            }
        })
        .collect::<Vec<_>>();
    json!({"type":"doc","version":1,"content":rows})
}
fn markdown(node: &Value) -> String {
    let children = || {
        list(node, "content")
            .iter()
            .map(markdown)
            .collect::<String>()
    };
    match s(node, "type") {
        "text" => {
            let mut text = s(node, "text").to_owned();
            for mark in list(node, "marks") {
                text = match s(mark, "type") {
                    "strong" => format!("**{text}**"),
                    "em" => format!("*{text}*"),
                    "code" => format!("\x60{text}\x60"),
                    "strike" => format!("~~{text}~~"),
                    "link" => format!("[{text}]({})", s(&mark["attrs"], "href")),
                    _ => text,
                };
            }
            text
        }
        "hardBreak" => "\n".into(),
        "paragraph" => format!("{}\n\n", children()),
        "heading" => format!(
            "{} {}\n\n",
            "#".repeat(node["attrs"]["level"].as_u64().unwrap_or(3).clamp(1, 6) as usize),
            children()
        ),
        "codeBlock" => format!(
            "~~~{}\n{}\n~~~\n\n",
            s(&node["attrs"], "language"),
            children()
        ),
        "blockquote" => format!("> {}\n\n", children().trim().replace('\n', "\n> ")),
        "orderedList" | "bulletList" => list(node, "content")
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let prefix = if node["type"] == "orderedList" {
                    format!("{}.", i + 1)
                } else {
                    "-".into()
                };
                format!("{prefix} {}\n", markdown(item).trim())
            })
            .collect(),
        "mention" | "emoji" | "inlineCard" => first(&node["attrs"], &["text", "shortName", "url"])
            .unwrap_or_default()
            .into(),
        "rule" => "\n---\n".into(),
        _ if node.is_string() => node.as_str().unwrap().into(),
        _ => children(),
    }
}
fn date(v: &Value) -> Value {
    let Some(text) = v.as_str() else {
        return Value::Null;
    };
    let parsed = chrono::DateTime::parse_from_rfc3339(text)
        .or_else(|_| chrono::DateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f%z"));
    json!(parsed.ok().map(|d| {
        d.to_utc()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }))
}
fn state(v: &Value) -> Value {
    json!({"name":first(v,&["name"]).unwrap_or("Open"),"category":if v["statusCategory"]["key"]=="done"{"closed"}else{"open"}})
}
fn jql(text: &str) -> String {
    format!(
        "\"{}\"",
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace(['\r', '\n'], " ")
    )
}
fn history(v: &Value) -> Value {
    let mut events = vec![];
    for entry in list(&v["changelog"], "histories") {
        for item in list(entry, "items") {
            let kind = match s(item, "field") {
                "summary" => "renamed",
                "status" => "state-changed",
                "assignee" if item["to"].is_null() => "unassigned",
                "assignee" => "assigned",
                "labels" if item["toString"].is_null() => "unlabeled",
                "labels" => "labeled",
                _ => continue,
            };
            events.push(json!({"id":format!("{}-{kind}-{}",s(entry,"id"),events.len()),"actor":actor(&entry["author"]),
                "createdAt":date(&entry["created"]),"kind":kind,"detail":first(item,&["toString","fromString"])}));
        }
    }
    Value::Array(events)
}

impl Tracker {
    fn site(&self) -> &str {
        s(&self.connection["fields"], "site")
    }
    fn send(&self, method: Method, path: &str, params: Option<&Value>) -> Result<Value> {
        let settings = credentials(&self.connection["fields"])?;
        let mut request = client::http()?
            .request(
                method,
                format!("https://{}/rest/api/3/{path}", s(&settings, "site")),
            )
            .basic_auth(s(&settings, "email"), Some(&self.token))
            .header("Accept", "application/json");
        if let Some(params) = params {
            request = request.json(params);
        }
        let resp = request
            .send()
            .map_err(|_| anyhow!("Unable to reach Jira Cloud"))?;
        client::decode(&client::content(resp, "Jira")?)
    }
    fn get(&self, path: &str) -> Result<Value> {
        self.send(Method::GET, path, None)
    }
    pub(super) fn probe_jira(&mut self) -> Result<()> {
        let user = self.get("myself")?;
        let mut scopes = vec![];
        for offset in (0..2500).step_by(100) {
            let page = self.get(&format!(
                "project/search?orderBy=name&maxResults=100&startAt={offset}"
            ))?;
            let projects = list(&page, "values");
            scopes.extend(projects.iter().map(|v| picked(v, &["key", "name"])));
            if projects.len() < 100 || flag(&page, "isLast") {
                break;
            }
        }
        self.connection["scopes"] = Value::Array(scopes);
        self.connection["workspace"] = json!(self.site());
        self.connection["account"] = json!(
            first(&user, &["displayName", "emailAddress", "accountId"])
                .context("No Jira account")?
        );
        Ok(())
    }
    fn entry(&self, project: &Value, scope: &str, v: &Value) -> Result<Value> {
        let key = required(v, "key")?;
        ensure!(
            key.to_uppercase()
                .starts_with(&format!("{}-", scope.to_uppercase())),
            "Jira issue moved to another project"
        );
        let fields = &v["fields"];
        let mut row = summary(project, scope, "jira", key)?;
        row["url"] = json!(format!("https://{}/browse/{}", self.site(), escape(key)));
        row["title"] = json!(required(fields, "summary")?);
        row["state"] = state(&fields["status"]);
        row["author"] = actor(&fields["reporter"]);
        row["createdAt"] = date(&fields["created"]);
        row["updatedAt"] = date(&fields["updated"]);
        row["closedAt"] = date(&fields["resolutiondate"]);
        row["assignees"] = Value::Array(
            std::iter::once(actor(&fields["assignee"]))
                .filter(Value::is_object)
                .collect(),
        );
        row["commentCount"] = json!(fields["comment"]["total"].as_u64().unwrap_or(0));
        row["labels"] = Value::Array(list(fields, "labels").iter().filter_map(label).collect());
        Ok(row)
    }
    pub(super) fn jira_list(
        &self,
        project: &Value,
        scope: &str,
        input: &Value,
        cursor: &Value,
        limit: u64,
    ) -> Result<(Vec<Value>, Value)> {
        let mut clauses = vec![format!("project = {}", jql(scope))];
        match s(input, "state") {
            "open" => clauses.push("statusCategory != Done".into()),
            "closed" => clauses.push("statusCategory = Done".into()),
            _ => {}
        }
        match s(input, "involvement") {
            "assigned" => clauses.push("assignee = currentUser()".into()),
            "authored" => clauses.push("reporter = currentUser()".into()),
            "mentioned" => bail!("Jira cannot filter by mentions"),
            _ => {}
        }
        if let Some(user) = first(input, &["assignee"]) {
            clauses.push(format!("assignee = {}", jql(user)));
        }
        for label in strings(input, "labels") {
            clauses.push(format!("labels = {}", jql(label)));
        }
        if let Some(query) = first(input, &["query"]) {
            if let Ok(n) = query.rsplit('-').next().unwrap_or("").parse::<u64>() {
                clauses.push(format!(
                    "(text ~ {} OR key = {})",
                    jql(query),
                    jql(&format!("{scope}-{n}"))
                ));
            } else {
                clauses.push(format!("text ~ {}", jql(query)));
            }
        }
        let text = format!(
            "{} ORDER BY {} DESC",
            clauses.join(" AND "),
            if input["sort"] == "created" {
                "created"
            } else {
                "updated"
            }
        );
        let mut body = json!({"jql":text,"maxResults":limit,"fields":FIELDS});
        if cursor.is_string() {
            body["nextPageToken"] = cursor.clone();
        }
        let data = self.send(Method::POST, "search/jql", Some(&body))?;
        Ok((
            list(&data, "issues")
                .iter()
                .map(|i| self.entry(project, scope, i))
                .collect::<Result<_>>()?,
            data["nextPageToken"].clone(),
        ))
    }
    fn jira_comments(&self, key: &str, offset: u64) -> Result<Value> {
        let data = self.get(&format!(
            "issue/{key}/comment?startAt={offset}&maxResults=100&orderBy=-created"
        ))?;
        let mut comments=list(&data,"comments").iter().filter_map(|v|Some(json!({"id":ref_id(v).ok()?,"author":actor(&v["author"]),
            "body":markdown(&v["body"]).trim(),"createdAt":date(&v["created"]),"url":format!("https://{}/browse/{key}?focusedCommentId={}",self.site(),escape(s(v,"id")))}))).collect::<Vec<_>>();
        let end = offset.saturating_add(comments.len() as u64);
        let total = data["total"].as_u64().unwrap_or(end);
        comments.reverse();
        Ok(
            json!({"comments":comments,"total":total,"nextCursor":(end<total&&end>offset).then(||end.to_string())}),
        )
    }
    fn jira_users(&self, project: &str, query: &str) -> Result<Value> {
        self.get(&format!(
            "user/assignable/search?project={}&maxResults=100&query={}",
            escape(project),
            escape(query)
        ))
    }

    pub(super) fn jira_request(
        &self,
        project: &Value,
        method: &str,
        input: &Value,
    ) -> Result<Value> {
        let scope = required(input, "scope")?;
        let key = escape(s(input, "key"));
        if method == "issues.templates" {
            return Ok(json!({"templates":[],"blankIssuesEnabled":true}));
        }
        if method == "issues.candidates" {
            let users = self.jira_users(scope, s(input, "query"))?;
            let labels = self.get("label?maxResults=100")?;
            let assignees = arr(&users)
                .iter()
                .filter_map(|user| {
                    let mut a = actor(user);
                    if a.is_null() {
                        return None;
                    }
                    a["id"] = json!(first(user, &["accountId"])?);
                    Some(a)
                })
                .collect::<Vec<_>>();
            return Ok(
                json!({"labels":list(&labels,"values").iter().filter_map(label).collect::<Vec<_>>(),"assignees":assignees,
                "assigneeSearch":true,"truncated":!flag(&labels,"isLast")||arr(&users).len()>=100}),
            );
        }
        let mut path = "issue".to_string();
        let mut issue = Value::Null;
        if method != "issues.create" {
            ensure!(!key.is_empty(), "Missing issue identifier");
            path.push_str(&format!("/{key}"));
            let fields = if method == "issues.detail" {
                format!(
                    "{},description&expand=transitions,changelog",
                    FIELDS.join(",")
                )
            } else {
                "status&expand=transitions".into()
            };
            issue = self.get(&format!("{path}?fields={fields}"))?;
            ensure!(
                s(&issue, "key").eq_ignore_ascii_case(&key),
                "Jira issue was moved or renamed"
            );
        }
        match method {
            "issues.detail" => {
                let mut item = self.entry(project, scope, &issue)?;
                let comments = self.jira_comments(&key, 0).unwrap_or_else(|_| {
                    item["commentsUnavailable"] = json!(true);
                    json!({"comments":[]})
                });
                let states = list(&issue, "transitions")
                    .iter()
                    .map(|t| state(&t["to"]))
                    .collect::<Vec<_>>();
                detail(
                    &mut item,
                    &self.connection,
                    markdown(&issue["fields"]["description"]).trim(),
                    states,
                    comments.clone(),
                );
                if comments["total"].is_number() {
                    item["commentCount"] = comments["total"].clone();
                }
                item["events"] = history(&issue);
                if let Ok(rights)=self.get(&format!("mypermissions?issueKey={key}&permissions=TRANSITION_ISSUES,ADD_COMMENTS,EDIT_ISSUES,ASSIGN_ISSUES")){
                    let allowed=|k:&str|flag(&rights["permissions"][k],"havePermission");
                    for (key,k) in [("setState","TRANSITION_ISSUES"),("comment","ADD_COMMENTS"),("edit","EDIT_ISSUES"),("labels","EDIT_ISSUES"),("assignees","ASSIGN_ISSUES")]{
                        item["viewerPermissions"][key]=json!(allowed(k));
                    }
                    item["writable"]=json!(item["viewerPermissions"].as_object().unwrap().values().any(|v|v==true));
                }
                return Ok(item);
            }
            "issues.comments" => return self.jira_comments(&key, positive(&input["cursor"])?),
            "issues.comment" => {
                ensure!(
                    input["audience"] != "internal",
                    "Jira internal notes are unavailable"
                );
                self.send(
                    Method::POST,
                    &format!("{path}/comment"),
                    Some(&json!({"body":adf(required(input,"body")?)})),
                )?;
            }
            "issues.setState" => {
                let target = required(input, "state")?;
                let selected = list(&issue, "transitions")
                    .iter()
                    .find(|v| {
                        s(&v["to"], "name").eq_ignore_ascii_case(target)
                            || s(v, "name").eq_ignore_ascii_case(target)
                    })
                    .context("Workflow transition unavailable")?;
                self.send(
                    Method::POST,
                    &format!("{path}/transitions"),
                    Some(&json!({"transition":{"id":ref_id(selected)?}})),
                )?;
            }
            "issues.create" | "issues.update" => {
                let mut fields = picked(input, &["labels"]);
                if input["title"].is_string() {
                    fields["summary"] = json!(required(input, "title")?);
                }
                if input["body"].is_string() {
                    fields["description"] = adf(s(input, "body"));
                }
                if input["assignees"].is_array() {
                    let users = strings(input, "assignees");
                    ensure!(users.len() <= 1, "Jira issues may have one assignee");
                    fields["assignee"] = if let Some(name) = users.first() {
                        let matches = self.jira_users(scope, name)?;
                        let id = arr(&matches)
                            .iter()
                            .find(|v| {
                                s(v, "displayName").eq_ignore_ascii_case(name)
                                    || s(v, "accountId") == *name
                            })
                            .and_then(|v| first(v, &["accountId"]))
                            .unwrap_or(name);
                        json!({"accountId":id})
                    } else {
                        Value::Null
                    };
                }
                if method == "issues.create" {
                    required(&fields, "summary")?;
                    let meta = self.get(&format!(
                        "issue/createmeta/{}/issuetypes?maxResults=100",
                        escape(scope)
                    ))?;
                    let types = list(&meta, "issueTypes");
                    let selected = types
                        .iter()
                        .find(|v| !flag(v, "subtask") && s(v, "name").eq_ignore_ascii_case("task"))
                        .or_else(|| types.iter().find(|v| !flag(v, "subtask")))
                        .context("No available Jira issue type")?;
                    fields["project"] = json!({"key":scope});
                    fields["issuetype"] = json!({"id":ref_id(selected)?});
                    let result = self.send(Method::POST, &path, Some(&json!({"fields":fields})))?;
                    let key = required(&result, "key")?;
                    return Ok(
                        json!({"key":key,"displayKey":key,"url":format!("https://{}/browse/{}",self.site(),escape(key))}),
                    );
                }
                self.send(Method::PUT, &path, Some(&json!({"fields":fields})))?;
            }
            _ => bail!("Unsupported Jira operation"),
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_and_adf() {
        for site in [
            "https://example.org",
            "team.atlassian.net.evil.test",
            "team.atlassian.net:88",
            "team.atlassian.net@other.test",
            "team.atlassian.net/path",
        ] {
            assert!(credentials(&json!({"site":site,"email":"u@example.org"})).is_err());
        }
        assert!(
            credentials(&json!({"site":"https://test.atlassian.net/","email":"u@example.org"}))
                .is_ok()
        );
        assert_eq!(markdown(&adf("한글\n안녕")).trim(), "한글\n\n안녕");
        assert_eq!(
            date(&json!("2026-01-02T10:30:12.123+0900")),
            "2026-01-02T01:30:12.123Z"
        );
    }
}
