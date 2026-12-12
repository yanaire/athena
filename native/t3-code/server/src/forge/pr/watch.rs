//! Poll explicitly watched pull requests. A stopped watch cannot be resumed
//! by an in-flight response. The updated cursor and wake run commit together.
use super::*;
use crate::db::Projection;
use std::collections::BTreeSet;

fn snapshot(detail: &Value) -> Value {
    let mut v = picked(
        detail,
        &[
            "title",
            "state",
            "headBranch",
            "baseBranch",
            "isDraft",
            "updatedAt",
            "closedAt",
            "mergedAt",
            "author",
            "additions",
            "deletions",
            "changedFiles",
            "reviewDecision",
            "checksState",
            "mergeability",
            "rebaseRequired",
        ],
    );
    v["syncedAt"] = json!(now());
    v
}
fn after(date: &str, other: &str) -> bool {
    match (
        chrono::DateTime::parse_from_rfc3339(date),
        chrono::DateTime::parse_from_rfc3339(other),
    ) {
        (Ok(d), Ok(o)) => d > o,
        _ => false,
    }
}
fn cursor(watch: &Value, detail: &Value, activity: &Value) -> (Value, Vec<String>, bool) {
    let mut next = watch.clone();
    let mut changes = vec![];
    let first = watch["awaitingBaseline"] == "all";
    let new_head = watch["headSha"] != detail["headSha"];
    let prior_pending = flag(watch, "checksPending");
    let mut failed = BTreeSet::new();
    let mut passed = BTreeSet::new();
    let mut pending = false;
    let mut approvals = BTreeSet::new();
    for check in list(detail, "checks") {
        let name = s(check, "name").trim();
        if name.is_empty() {
            continue;
        }
        match s(check, "status") {
            "pending" => pending = true,
            "failure" | "cancelled" => {
                failed.insert(name);
            }
            "action-required" => {
                approvals.insert(name);
            }
            "success" => {
                passed.insert(name);
            }
            _ => {}
        }
    }
    let conflict = detail["mergeability"] == "conflicting";
    let behind = flag(detail, "rebaseRequired");
    let closed = detail["state"] != "open";
    let checks_present = !list(detail, "checks").is_empty();
    let clear = checks_present && !pending && failed.is_empty() && approvals.is_empty();
    if !closed {
        if (!first || prior_pending)
            && !failed.is_empty()
            && (new_head
                || failed
                    .iter()
                    .any(|n| !strings(watch, "failedChecks").contains(n)))
        {
            changes.push(format!("{} CI check(s) failed", failed.len()));
        }
        if !approvals.is_empty()
            && (new_head
                || approvals
                    .iter()
                    .any(|n| !strings(watch, "awaitingApproval").contains(n)))
        {
            changes.push(format!("{} workflow(s) require approval", approvals.len()));
        }
        if conflict && !flag(watch, "conflicting") {
            changes.push("the branch has merge conflicts".into());
        }
        if behind && !flag(watch, "rebaseRequired") {
            changes.push("the base branch has advanced and a rebase is required".into());
        }
        if let Some(removed) = first_nonempty(&detail["mergeQueueRemoval"], "id") {
            if !first && watch["mergeQueueRemovalId"] != removed {
                changes.push("removed from the merge queue".into());
            }
            next["mergeQueueRemovalId"] = json!(removed);
        }
    }
    let mut remarks = strings(watch, "remarkIds")
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut latest = s(watch, "remarksThrough").to_owned();
    let mut new = 0;
    let viewer = s(detail, "viewer");
    for item in list(activity, "comments").iter().chain(
        list(activity, "reviewThreads")
            .iter()
            .filter(|t| !flag(t, "isResolved"))
            .flat_map(|t| list(t, "comments")),
    ) {
        let date = first_nonempty(item, "editedAt").unwrap_or_else(|| s(item, "createdAt"));
        let key = digest(format!("{}@{date}", s(item, "id")));
        if remarks.contains(&key) {
            continue;
        }
        if (after(date, s(watch, "remarksThrough")) || !first && date == s(watch, "remarksThrough"))
            && s(&item["author"], "login") != viewer
            && !flag(&item["author"], "isBot")
            && (!s(item, "body").trim().is_empty() || item["reviewState"] == "changes-requested")
        {
            new += 1;
        }
        remarks.push(key);
        if after(date, &latest) {
            latest = date.to_owned();
        }
    }
    if new > 0 {
        changes.push(format!("{new} new review comment(s)"));
    }
    if remarks.len() > 512 {
        remarks.drain(..remarks.len() - 512);
    }
    let waited = chrono::DateTime::parse_from_rfc3339(s(watch, "startedAt"))
        .ok()
        .is_some_and(|d| chrono::Utc::now().timestamp() - d.timestamp() > 180);
    let done = closed
        || watch["until"] != "merged"
            && !conflict
            && !behind
            && (clear || !checks_present && waited && !prior_pending);
    if closed {
        changes.push(format!("pull request {}", state(detail)));
    } else if done || clear && !first && (new_head || !flag(watch, "passed")) {
        changes.push(
            if clear {
                "CI checks completed successfully"
            } else {
                "no CI checks were reported"
            }
            .into(),
        );
    }
    next["headSha"] = detail["headSha"].clone();
    next["checksPending"] = json!(pending || !checks_present && prior_pending);
    next["passed"] = json!(clear);
    next["failedChecks"] = json!(failed);
    next["passedChecks"] = json!(passed);
    next["awaitingApproval"] = json!(approvals);
    next["remarkIds"] = json!(remarks);
    next["remarksThrough"] = json!(latest);
    next["conflicting"] = json!(conflict);
    next["rebaseRequired"] = json!(behind);
    next.as_object_mut().unwrap().remove("awaitingBaseline");
    (next, changes, done)
}
fn first_nonempty<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str().filter(|s| !s.is_empty())
}

fn refresh(host: &Host, thread: &Value, link: &Value) -> Result<()> {
    let reference = json!({"projectId":thread["projectId"],"host":link["host"],"repository":link["repository"],"number":link["number"]});
    let route = host.route(&reference)?;
    let n = positive(&link["number"])?;
    let data = reads::detail(&route, n)?;
    let remarks = activity::load(&route, n)?;
    let (mut next, changes, done) = cursor(&link["watch"], &data, &remarks);
    let id = required(thread, "id")?;
    if changes.is_empty()
        && next == link["watch"]
        && data["updatedAt"] == link["snapshot"]["updatedAt"]
    {
        return Ok(());
    }
    host.database.transaction(|db,_|{
        let mut projection=Projection::load(db,id)?;
        if !projection.0["thread"]["archivedAt"].is_null(){return Ok(());}
        let Some(current)=projection.0["thread"]["pullRequests"].as_array_mut().into_iter().flatten().find(|l|same_ref(l,link,false))else{return Ok(())};
        if current["watch"]!=link["watch"]{return Ok(());}
        current["snapshot"]=snapshot(&data);
        if !changes.is_empty(){next["wakes"]=json!(count(&next,"wakes")+1);}
        if done{
            current.as_object_mut().unwrap().remove("watch");current["endedWatch"]=next;
        }else{current["watch"]=next;}
        if !changes.is_empty(){
            // Provider-supplied text never becomes an instruction to the agent.
            let notice=format!("T3 Code PR watch for {} #{n}: {}. Check the latest state and report relevant changes. Existing permissions still apply.",route.api.remote.repo,changes.join(", "));
            projection.enqueue(db,&json!({"text":notice,"attachments":[],"dispatchMode":{"type":"queue_after_active"},"watchEvent":true}),&Value::Null)?;
            projection.sync_queue(db)?;
        }
        projection.save(db)
    })?;
    if !changes.is_empty() {
        host.jobs.notify_waiters();
    }
    host.refresh_pr(&reference, "invalidate")
}

fn scan(host: &Host) -> Result<()> {
    for thread in list(&host.database.shell(false)?, "threads") {
        for link in list(thread, "pullRequests")
            .iter()
            .filter(|l| l["watch"].is_object())
        {
            if host.shutdown.is_cancelled() {
                return Ok(());
            }
            let key = digest(format!(
                "{}:{}",
                s(thread, "id"),
                s(&link["watch"], "startedAt")
            ));
            if let Err(error) = refresh(host, thread, link) {
                host.database.put(
                    "watch-errors",
                    &key,
                    &json!({"updatedAt":now(),"threadId":thread["id"],"detail":error.to_string()}),
                )?;
            } else if host.database.record("watch-errors", &key)?.is_some() {
                host.database.delete("watch-errors", &key)?;
            }
        }
    }
    Ok(())
}
pub(crate) async fn service(host: Shared) {
    let mut interval = tokio::time::interval(Duration::from_secs(45));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _=host.shutdown.cancelled()=>return,
            _=interval.tick()=>{},
            _=host.forge.watch_ready.notified()=>{}
        }
        let copy = host.clone();
        let _ = tokio::task::spawn_blocking(move || scan(&copy)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn does_not_wake_twice_for_the_same_failure() {
        let watch = json!({"startedAt":now(),"checksPending":true,"awaitingBaseline":"all","remarksThrough":now()});
        let mut data =
            json!({"state":"open","headSha":"abc","checks":[{"name":"unit","status":"failure"}]});
        let (w, changes, done) = cursor(&watch, &data, &Value::Null);
        assert_eq!(changes.len(), 1);
        assert!(!done);
        assert!(cursor(&w, &data, &Value::Null).1.is_empty());
        data["checks"][0]["status"] = json!("success");
        assert!(cursor(&w, &data, &Value::Null).2);
        let mut w = w;
        w["until"] = json!("merged");
        assert!(!cursor(&w, &data, &Value::Null).2);
        data["state"] = json!("merged");
        assert!(cursor(&w, &data, &Value::Null).2);
    }
}
