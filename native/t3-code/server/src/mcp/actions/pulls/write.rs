use super::*;

fn line(v: &Value) -> Result<Value> {
    let path = required(v, "path")?;
    crate::files::relative(path)?;
    let position = |n: &Value| {
        if v["side"] == "old" {
            json!({"kind":"deleted","oldLine":n})
        } else {
            json!({"kind":"added","newLine":n})
        }
    };
    let mut result =
        json!({"body":required(v,"body")?,"path":path,"position":position(&v["line"])});
    if let Some(start) = v.get("startLine") {
        ensure!(
            start.as_u64() <= v["line"].as_u64(),
            "Range start must not exceed the end line"
        );
        result["startPosition"] = position(start);
    }
    Ok(result)
}
impl Call<'_> {
    fn pr_update(&self, target: &Value) -> Result<Value> {
        let input = self.input;
        let mut changes = Vec::new();
        if input["title"].is_string() || input["body"].is_string() {
            changes.push(("update", pick(input, &["title", "body"])));
        }
        for (key, applied) in [("addLabels", true), ("removeLabels", false)] {
            if !rows(input, key).is_empty() {
                changes.push(("setLabels", json!({"labels":input[key],"applied":applied})));
            }
        }
        if !rows(input, "requestReviewers").is_empty() {
            let mut reviewers = Vec::new();
            for entry in rows(input, "requestReviewers") {
                let name = entry
                    .as_str()
                    .context("Expected reviewer name")?
                    .trim_start_matches('@');
                if let Some((org, slug)) = name.split_once('/') {
                    ensure!(
                        s(target, "repository").split('/').next() == Some(org)
                            && !slug.contains('/')
                            && !slug.is_empty(),
                        "Expected the repository's org/team"
                    );
                    reviewers.push(json!({"kind":"team","id":slug}));
                } else {
                    reviewers.push(json!({"kind":"user","id":name}));
                }
            }
            changes.push((
                "requestReviewers",
                json!({"reviewers":reviewers,"requested":true}),
            ));
        }
        if input["state"] == "open" {
            changes.push(("runAction", json!({"action":"reopen"})));
        }
        if let Some(ready) = input["ready"].as_bool() {
            changes.push((
                "runAction",
                json!({"action":if ready{"ready"}else{"draft"}}),
            ));
        }
        if input["state"] == "closed" {
            changes.push(("runAction", json!({"action":"close"})));
        }
        ensure!(!changes.is_empty(), "Specify an update");
        let mut done = Vec::new();
        for (method, args) in changes {
            if let Err(error) = self.pr(method, target, args) {
                if done.is_empty() {
                    return Err(error);
                }
                bail!(
                    "Already applied {}. Could not apply {method}: {error}. Refresh before retrying.",
                    done.join(", ")
                );
            }
            done.push(method);
        }
        Ok(compact(target))
    }

    fn pr_merge(&self, target: &Value) -> Result<Value> {
        let input = self.input;
        let mut action = json!({"expectedHeadSha":required(input,"expectedHeadSha")?,"action":if flag(input,"auto"){"enable-auto-merge"}else{"merge"}});
        if let Some(method) = input.get("method") {
            action["mergeMethod"] = method.clone();
        }
        if flag(input, "stack") {
            let stack = self.pr("stack", target, Value::Null)?;
            let layers = rows(&stack, "layers");
            let i = layers
                .iter()
                .position(|v| v["number"] == target["number"])
                .context("Pull request is not in a stack")?;
            ensure!(
                layers[i]["headSha"] == action["expectedHeadSha"],
                "Pull request head changed"
            );
            let affected = layers[..=i]
                .iter()
                .filter(|v| v["state"] != "merged")
                .map(|v| pick(v, &["number", "headSha"]))
                .collect::<Vec<_>>();
            action["stackNumber"] = stack["number"].clone();
            action["expectedStackHeads"] = json!(affected);
        }
        self.pr("runAction", target, action)?;
        let after = match self.pr("summary", target, Value::Null) {
            Ok(detail) => pick(&detail, &["state"]),
            Err(e) => {
                json!({"state":null,"note":format!("Host accepted the action but refresh failed: {e}. Check the PR before retrying.")})
            }
        };
        Ok(merged(compact(target), after))
    }

    pub(super) fn pr_write(&self, mut target: Value) -> Result<Value> {
        self.may_write()?;
        let input = self.input;
        let routing = self.pr("routing", &target, Value::Null)?;
        target["expectedAccountId"] = json!(required(&routing, "accountId")?);
        match self.name {
            "pull_request_update" => self.pr_update(&target),
            "pull_request_merge" => self.pr_merge(&target),
            "pull_request_respond" => {
                let thread = input.get("reviewThreadId");
                let resolve = input.get("resolved");
                ensure!(
                    thread.is_some() || resolve.is_none(),
                    "Provide the review thread to resolve"
                );
                ensure!(
                    input["body"].is_string() || resolve.is_some(),
                    "Write a reply or set resolved"
                );
                if let Some(body) = input.get("body") {
                    self.pr(
                        if thread.is_some() {
                            "replyToThread"
                        } else {
                            "comment"
                        },
                        &target,
                        json!({"body":body,"threadId":thread}),
                    )?;
                }
                if let Some(value) = resolve {
                    self.pr(
                        "setThreadResolution",
                        &target,
                        json!({"resolved":value,"threadId":thread}),
                    )
                    .with_context(|| {
                        if input["body"].is_string() {
                            "Reply sent, but resolution failed. Do not send the reply again."
                        } else {
                            "Resolution failed"
                        }
                    })?;
                }
                Ok(merged(
                    compact(&target),
                    json!({"replied":input["body"].is_string(),"resolved":resolve}),
                ))
            }
            "pull_request_review" => {
                if input["verdict"] == "approve" {
                    required(input, "expectedHeadSha")
                        .context("Approving requires the head SHA you reviewed")?;
                }
                let mut args = pick(input, &["expectedHeadSha", "verdict", "body"]);
                let comments = rows(input, "comments")
                    .iter()
                    .map(line)
                    .collect::<Result<Vec<_>>>()?;
                args["comments"] = Value::Array(comments);
                self.pr("submitReview", &target, args)?;
                Ok(compact(&target))
            }
            _ => bail!("Invalid pull request operation"),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_comments_stay_on_one_side() {
        let old = json!({"path":"source.rs","body":"note","side":"old","startLine":2,"line":3});
        assert_eq!(
            line(&old).unwrap()["startPosition"],
            json!({"kind":"deleted","oldLine":2})
        );
        assert!(line(&merged(old, json!({"line":1}))).is_err());
    }
}
