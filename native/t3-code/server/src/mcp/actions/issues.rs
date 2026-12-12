use super::*;

pub(super) const NAMES: &[&str] = &[
    "list_issues",
    "read_issue",
    "create_issue",
    "comment_on_issue",
    "set_issue_state",
    "link_issue",
    "unlink_issue",
    "list_thread_issues",
];

fn compact(mut row: Value) -> Value {
    row["author"] = row["author"]["login"].clone();
    for (k, attr) in [("assignees", "login"), ("labels", "name")] {
        row[k] = Value::Array(rows(&row, k).iter().map(|v| v[attr].clone()).collect());
    }
    if row["comments"].is_array() {
        row["commentsTruncated"] =
            json!(row["commentsCursor"].is_string() || flag(&row, "commentsUnavailable"));
        row["comments"] = Value::Array(
            rows(&row, "comments")
                .iter()
                .map(|v| {
                    merged(
                        pick(v, &["id", "body", "createdAt", "internal"]),
                        json!({"author":v["author"]["login"]}),
                    )
                })
                .collect(),
        );
        row.as_object_mut().unwrap().remove("events");
    }
    row
}

impl Call<'_> {
    pub(super) fn issues(&self) -> Result<Value> {
        let input = self.input;
        let thread = self.thread_id();
        let link = matches!(self.name, "link_issue" | "unlink_issue");
        let owner = if link || self.name == "list_thread_issues" {
            self.projection(thread, link)?.0["thread"].clone()
        } else {
            self.caller.clone()
        };
        if self.name == "list_thread_issues" {
            return Ok(json!({"issues":rows(&owner,"issues")}));
        }
        let project = input["projectId"]
            .as_str()
            .or_else(|| owner["projectId"].as_str())
            .context("Missing project")?;
        let issue = |method: &str, v: &Value| self.host.forge_api(&format!("issues.{method}"), v);
        if self.name == "list_issues" {
            let args = merged(
                json!({"state":"open","projectId":project}),
                pick(input, &["query", "limit", "state", "cursors"]),
            );
            let list = issue("list", &args)?;
            let values = rows(&list, "entries")
                .iter()
                .cloned()
                .map(compact)
                .collect::<Vec<_>>();
            return Ok(merged(
                pick(&list, &["errors", "nextCursors", "truncated"]),
                json!({"issues":values}),
            ));
        }
        if self.name == "create_issue" {
            self.may_write()?;
            let scope = self
                .host
                .issue_scope_for(project, input["scope"].as_str())?;
            let mut args = merged(scope.clone(), json!({"labels":[],"assignees":[],"body":""}));
            args = merged(args, pick(input, &["title", "body", "labels", "assignees"]));
            return Ok(merged(scope, issue("create", &args)?));
        }
        let target = if let Some(url) = input["url"].as_str() {
            ensure!(input["key"].is_null(), "Use either url or key");
            self.host.forge_address(project, url, true)?
        } else {
            let key = required(input, "key")?.trim_start_matches('#');
            merged(self.host.issue_scope(project)?, json!({"key":key}))
        };
        match self.name {
            "read_issue" => Ok(merged(target.clone(), compact(issue("detail", &target)?))),
            "set_issue_state" | "comment_on_issue" => {
                self.may_write()?;
                let (method, keys) = if self.name == "set_issue_state" {
                    ("setState", &["state"][..])
                } else {
                    ("comment", &["body", "audience"][..])
                };
                issue(method, &merged(target.clone(), pick(input, keys)))?;
                Ok(target)
            }
            "link_issue" | "unlink_issue" => {
                let existing = rows(&owner, "issues").iter().find(|row| {
                    ["host", "tracker", "scope", "key"]
                        .iter()
                        .all(|k| row[*k] == target[*k])
                });
                if self.name == "unlink_issue" {
                    if existing.is_some() {
                        self.dispatch(thread, "thread.issue.unlink", target.clone())?;
                    }
                    return Ok(merged(
                        target,
                        json!({"wasLinked":existing.is_some(),"url":existing.map(|v|&v["url"])}),
                    ));
                }
                let detail = if let Some(row) = existing {
                    row.clone()
                } else {
                    let entry = issue("detail", &target)?;
                    let mut args = merged(
                        target.clone(),
                        pick(&entry, &["url", "title", "displayKey"]),
                    );
                    args["source"] = json!("agent");
                    self.dispatch(thread, "thread.issue.link", args)?;
                    entry
                };
                Ok(merged(
                    target,
                    json!({"url":detail["url"],"alreadyLinked":existing.is_some()}),
                ))
            }
            _ => bail!("Invalid issue tool"),
        }
    }
}
