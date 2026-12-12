use super::*;

fn same(a: &Value, b: &Value) -> bool {
    s(a, "host").eq_ignore_ascii_case(s(b, "host"))
        && s(a, "repository").eq_ignore_ascii_case(s(b, "repository"))
        && a["number"] == b["number"]
}
fn group(values: &[Value], state: bool) -> Value {
    let mut grouped = BTreeMap::<String, Value>::new();
    for v in values {
        let mut fields = pick(v, &["host", "repository"]);
        if state {
            fields["state"] = v["snapshot"]["state"].clone();
        }
        let entry = grouped
            .entry(fields.to_string())
            .or_insert_with(|| merged(fields, json!({"numbers":[]})));
        entry["numbers"]
            .as_array_mut()
            .unwrap()
            .push(v["number"].clone());
    }
    Value::Array(grouped.into_values().collect())
}

impl Call<'_> {
    pub(super) fn set_link(
        &self,
        thread: &str,
        target: &Value,
        kind: &str,
        extra: Value,
    ) -> Result<()> {
        let fields = merged(compact(target), extra);
        self.host.command("orchestration.dispatchCommand",&merged(fields,json!({
            "threadId":thread,"commandId":derived_id(&self.key,&target.to_string()),"type":format!("thread.pull-request.{kind}")})))?;
        Ok(())
    }
    pub(super) fn pr_links(&self) -> Result<Value> {
        let input = self.input;
        let thread = self.thread_id();
        let p = self.projection(thread, self.name != "list_thread_pull_requests")?;
        let owner = &p.0["thread"];
        let project = required(owner, "projectId")?;
        let links = rows(owner, "pullRequests");
        let matches = |v: &&Value| {
            rows(input, "states").is_empty()
                || rows(input, "states").contains(&v["snapshot"]["state"])
        };
        let locate = |v: &Value| {
            if v["url"].is_null() && v["number"].is_null() && links.len() == 1 {
                let link = &links[0];
                ensure!(
                    (!v["repository"].is_string() || v["repository"] == link["repository"])
                        && (!v["host"].is_string() || v["host"] == link["host"]),
                    "Repository does not match this thread"
                );
                return Ok(merged(compact(link), json!({"projectId":project})));
            }
            self.host.pull_target(project, &self.turn.cwd, v)
        };
        match self.name {
            "list_thread_pull_requests" => {
                let scope = json!([thread, input["states"]]);
                let cursor = decode(input, &scope)?;
                let offset = cursor.as_u64().unwrap_or(0) as usize;
                let all = links.iter().filter(matches).collect::<Vec<_>>();
                let page = all
                    .iter()
                    .skip(offset)
                    .take(50)
                    .map(|v| threads::pr_summary(v))
                    .collect::<Vec<_>>();
                let end = offset.saturating_add(page.len());
                let next = token(&scope, json!((end < all.len()).then_some(end)));
                let mut stacks = BTreeMap::<String, Value>::new();
                for link in &all {
                    let stack = &link["stack"];
                    if !rows(stack, "layers").is_empty() {
                        stacks.entry(format!("{}:{}/{}",link["host"],link["repository"],stack["number"])).or_insert_with(||
                            json!({"kind":"native","numbers":rows(stack,"layers").iter().map(|l|&l["number"]).collect::<Vec<_>>()})
                        );
                    }
                }
                return Ok(
                    json!({"pullRequests":page,"nextCursor":next,"chains":stacks.into_values().collect::<Vec<_>>()}),
                );
            }
            "link_pull_requests" => {
                let mut linked = Vec::new();
                let mut existing = Vec::new();
                let mut invalid = Vec::new();
                for url in rows(input, "urls") {
                    let Ok(target) = locate(&json!({"url":url})) else {
                        invalid.push(url);
                        continue;
                    };
                    if linked
                        .iter()
                        .chain(existing.iter())
                        .any(|v| same(v, &target))
                    {
                        continue;
                    }
                    if links.iter().any(|v| same(v, &target)) {
                        existing.push(target);
                    } else {
                        self.set_link(thread, &target, "link", json!({"source":"agent"}))?;
                        linked.push(target);
                    }
                }
                return Ok(
                    json!({"linked":group(&linked,false),"alreadyLinked":group(&existing,false),
                    "linkedCount":linked.len()+existing.len(),"invalidUrls":invalid}),
                );
            }
            "unlink_pull_requests" => {
                let remove = links.iter().filter(matches).cloned().collect::<Vec<_>>();
                for v in &remove {
                    self.set_link(thread, v, "unlink", Value::Null)?;
                }
                return Ok(
                    json!({"unlinked":group(&remove,true),"unlinkedCount":remove.len(),"remaining":links.len()-remove.len()}),
                );
            }
            _ => {}
        }
        let target = locate(input)?;
        let known = links.iter().find(|v| same(v, &target));
        let was = known.is_some();
        let result = match self.name {
            "link_pull_request" => {
                if !was {
                    self.set_link(thread, &target, "link", json!({"source":"agent"}))?;
                }
                json!({"alreadyLinked":was})
            }
            "unlink_pull_request" => {
                if was {
                    self.set_link(thread, &target, "unlink", Value::Null)?;
                }
                json!({"wasLinked":was})
            }
            "watch_pull_request" | "unwatch_pull_request" => {
                let watch = self.name == "watch_pull_request";
                let previous = known.is_some_and(|v| v["watch"].is_object());
                let mut args =
                    json!({"watching":watch,"link":{"source":"agent","url":target["url"]}});
                if watch {
                    let summary = self.pr("summary", &target, Value::Null)?;
                    if matches!(s(&summary, "state"), "closed" | "merged") {
                        if previous {
                            self.set_link(thread, &target, "watch", json!({"watching":false}))?;
                        }
                        return Ok(merged(
                            compact(&target),
                            json!({"watching":false,"wasWatching":previous,"state":summary["state"]}),
                        ));
                    }
                    if let Some(until) = input.get("until") {
                        args["until"] = until.clone();
                    }
                    args["checksPending"] = json!(summary["checksState"] == "pending");
                    args["expectedEndedWatch"] =
                        known.map_or(Value::Null, |v| v["endedWatch"]["startedAt"].clone());
                }
                if watch || previous {
                    self.set_link(thread, &target, "watch", args)?;
                }
                json!({"watching":watch,"wasWatching":previous})
            }
            _ => bail!("Invalid pull request link tool"),
        };
        Ok(merged(compact(&target), result))
    }
}
