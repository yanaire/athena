//! Actions issued from a user-authored step. Network calls run outside
//! the SQLite write transaction. Ambiguous writes are never auto-repeated.
use super::*;
use crate::schedule::clock;
use journal::{Journal, complete, option};
use std::collections::HashSet;

const WRITES: &str = "workflow-forge-writes";
fn project(host: &Host, options: &Value) -> Result<String> {
    let key = required(options, "project")?;
    let info = if Path::new(key).is_absolute() {
        let path = host.roots.resolve(Path::new(key))?;
        let projects = host.database.shell(false)?;
        list(&projects, "projects")
            .iter()
            .find(|p| {
                p["workspaceRoot"]
                    .as_str()
                    .is_some_and(|s| Path::new(s) == path)
            })
            .context("Project is not registered")?
            .clone()
    } else {
        host.project(key)?
    };
    host.project_root(&info)?;
    Ok(required(&info, "id")?.into())
}
fn pick(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|k| v.get(*k).map(|v| ((*k).to_owned(), v.clone())))
            .collect(),
    )
}
fn canonical(v: &Value, issue: bool) -> Result<Value> {
    required(v, "projectId")?;
    if issue {
        for k in ["tracker", "scope", "key"] {
            required(v, k)?;
        }
        Ok(pick(v, &["projectId", "tracker", "host", "scope", "key"]))
    } else {
        for k in ["host", "repository"] {
            required(v, k)?;
        }
        ensure!(
            v["number"].as_u64().is_some_and(|n| n > 0),
            "Missing pull request number"
        );
        Ok(pick(v, &["projectId", "host", "repository", "number"]))
    }
}
fn address(host: &Host, v: &Value, issue: bool) -> Result<Value> {
    if v["project"].is_string() {
        return host.forge_address(&project(host, v)?, required(v, "url")?, issue);
    }
    canonical(v, issue)
}
pub(super) fn reference(v: &Value, seen: &Value) -> Result<Value> {
    let issue = v["tracker"].is_string();
    let address = canonical(v, issue)?;
    let (kind, key, state) = if issue {
        (
            "issue",
            json!([
                v["tracker"],
                v["host"].as_str().unwrap_or(""),
                required(v, "scope")?.to_lowercase(),
                v["key"]
            ]),
            seen["state"]["category"].as_str(),
        )
    } else {
        (
            "pullRequest",
            json!([v["host"], v["repository"], v["number"]]),
            seen["state"].as_str(),
        )
    };
    Ok(
        json!({"kind":kind,"key":key.to_string(),"address":address,"title":seen["title"].as_str().unwrap_or_default(),
        "url":seen["url"].as_str(),"state":state}),
    )
}
fn page(host: &Host, options: &Value, issue: bool, cursors: &Value) -> Result<Value> {
    let mut input = pick(
        options,
        &["state", "limit", "labels", "query", "assignee", "sort"],
    );
    if input["state"].is_null() {
        input["state"] = json!("open");
    }
    ensure!(
        matches!(input["state"].as_str(), Some("open" | "closed" | "all"))
            || (!issue && input["state"] == "merged"),
        "Invalid state"
    );
    input["projectId"] = json!(project(host, options)?);
    input["cursors"] = cursors.clone();
    let result = host.forge_api(
        if issue {
            "issues.list"
        } else {
            "pullRequests.list"
        },
        &input,
    )?;
    if let Some(e) = list(&result, "errors").first()
        && (list(&result, "entries").is_empty() || options["kind"].is_string())
    {
        bail!(
            "{}",
            e["message"].as_str().unwrap_or("Could not list items")
        );
    }
    ensure!(
        !list(&result, if issue { "scopes" } else { "providers" }).is_empty(),
        "No issue tracker or repository for this project"
    );
    Ok(result)
}
fn write_once(
    host: &Host,
    doc: &Value,
    step: Option<&str>,
    index: usize,
    method: &str,
    args: &Value,
) -> Result<Value> {
    let id = digest(json!([doc["run"]["runId"], step, index]).to_string());
    let stamp = digest(json!([method, args]).to_string());
    let previous = host.database.edit_records(|db| {
        if let Some(v) = records::read(db, WRITES, &id)? {
            return Ok(Some(v));
        }
        records::put(
            db,
            WRITES,
            &id,
            &json!({"run":doc["run"]["runId"],"stamp":stamp}),
        )?;
        Ok(None)
    })?;
    if let Some(v) = previous {
        ensure!(
            v["stamp"] == stamp,
            "A replayed {method} changed its arguments. Verify the previous action before starting another run."
        );
        return v.get("result").cloned().with_context(||format!("The previous {method} may have succeeded. Verify it on the host before starting another run."));
    }
    let result = host.forge_api(method, args)?;
    host.database.put(
        WRITES,
        &id,
        &json!({"run":doc["run"]["runId"],"stamp":stamp,"result":result}),
    )?;
    Ok(result)
}
pub(super) fn execute(j: &mut Journal, op: &str, args: &[Value]) -> Result<Value> {
    let host = j.host.context("Workflow service is unavailable")?;
    let (group, verb) = op.split_once('.').context("Expected a host operation")?;
    let issue = group == "issues";
    let options = args.first().context("Missing arguments")?;
    if verb == "list" {
        return Ok(page(host, options, issue, &Value::Null)?["entries"].take());
    }
    let mut input = if verb == "create" {
        host.issue_scope(&project(host, options)?)?
    } else {
        address(host, options, issue)?
    };
    let step = j.code_step.as_deref();
    let text = || {
        args.get(1)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .context("Missing action, state or comment")
    };
    match verb {
        "create" if issue => {
            input["title"] = json!(required(options, "title")?);
            input["body"] = json!(options["body"].as_str().unwrap_or_default());
            for k in ["labels", "assignees"] {
                input[k] = json!(list(options, k));
            }
        }
        "read" => {}
        "comment" => input["body"] = json!(text()?),
        "setState" if issue => input["state"] = json!(text()?),
        "act" if !issue => {
            input["action"] = json!(text()?);
            if let Some(opt) = args.get(2)
                && opt["mergeMethod"].is_string()
            {
                input["mergeMethod"] = opt["mergeMethod"].clone();
            }
            if options["headSha"].is_string() {
                input["expectedHeadSha"] = options["headSha"].clone();
            }
        }
        _ => bail!("Unsupported operation {op}"),
    }
    let result = if verb == "read" {
        host.forge_api(&format!("{group}.detail"), &input)?
    } else {
        j.call_index += 1;
        write_once(
            host,
            &j.doc,
            step,
            j.call_index,
            if verb == "act" {
                "pullRequests.runAction"
            } else {
                op
            },
            &input,
        )?
    };
    let seen = if verb == "create" {
        input["key"] = result["key"].clone();
        json!({"url":result["url"],"title":input["title"],"state":{"category":"open"}})
    } else if verb == "read" {
        result.clone()
    } else {
        options.clone()
    };
    journal::reference(
        &mut j.doc,
        reference(&input, &seen)?,
        step.unwrap_or("onEnd"),
    );
    Ok(if matches!(verb, "read" | "create") {
        result
    } else {
        Value::Null
    })
}

fn standing(detail: &Value) -> Value {
    let checks = list(detail, "checks")
        .iter()
        .filter(|v| !flag(v, "placeholder"));
    let required = checks.clone().any(|v| flag(v, "required"));
    let mut status = "none";
    for check in checks.filter(|v| !required || flag(v, "required")) {
        match check["status"].as_str() {
            Some("pending") => {
                status = "pending";
                break;
            }
            Some("failure" | "cancelled" | "action-required") => status = "failing",
            _ if status == "none" => status = "passing",
            _ => {}
        }
    }
    json!({"state":detail["state"],"checks":status,"mergeability":detail["mergeability"],"url":detail["url"]})
}
fn settled(state: &mut Value, summary: &Value, at: i64) -> bool {
    if summary["state"] != "open" {
        return true;
    }
    if state["options"]["until"] != "checks" {
        return false;
    }
    if summary["checks"] == "none" {
        let start = state["emptySince"].as_i64().unwrap_or(at);
        state["emptySince"] = json!(start);
        return at - start >= 120_000;
    }
    state["emptySince"] = Value::Null;
    summary["checks"] != "pending"
}
pub(super) fn poll(host: &Host, doc: &mut Value) -> Result<()> {
    let now = Utc::now();
    let names = doc["states"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v["op"] == "pullRequests.wait")
        .map(|(k, _)| k.clone())
        .collect::<Vec<_>>();
    for name in names {
        let state = &mut doc["states"][&name];
        if let Some(until) = state["until"].as_str()
            && clock::date(until)? <= now
        {
            complete(doc, &name, option(None), Value::Null)?;
            continue;
        }
        if let Some(next) = state["pollAt"].as_str()
            && clock::date(next)? > now
        {
            continue;
        }
        state["pollAt"] = json!(clock::iso(now + chrono::Duration::minutes(1)));
        let address = address(host, &state["address"], false)?;
        match host.forge_api("pullRequests.detail", &address) {
            Ok(v) => {
                let summary = standing(&v);
                state["lastError"] = Value::Null;
                let done = settled(state, &summary, now.timestamp_millis());
                journal::reference(doc, reference(&address, &v)?, &name);
                if done {
                    complete(doc, &name, option(Some(&summary)), summary)?;
                }
            }
            Err(e) => state["lastError"] = json!(e.to_string()),
        }
    }
    Ok(())
}

fn matches_opened(
    trigger: &Value,
    row: &Value,
    since: chrono::DateTime<Utc>,
    created: chrono::DateTime<Utc>,
) -> bool {
    created >= since
        && list(trigger, "labels").iter().all(|label| {
            list(row, "labels").iter().any(|item| {
                item["name"]
                    .as_str()
                    .zip(label.as_str())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            })
        })
}
pub(super) fn opened(host: &Host, timer: &Value) -> Result<Vec<Value>> {
    let trigger = &timer["trigger"];
    let issue = trigger["kind"] == "issues";
    let mut options = trigger.clone();
    let since = clock::date(required(timer, "since")?)?;
    options["state"] = json!("all");
    options["limit"] = json!(100);
    if issue {
        options["sort"] = json!("created");
    }
    let mut cursors = json!({});
    let mut seen = HashSet::new();
    let mut fresh = Vec::new();
    loop {
        ensure!(
            seen.len() < 100 && seen.insert(cursors.to_string()),
            "Too many tracker pages or a repeated page cursor"
        );
        let result = page(host, &options, issue, &cursors)?;
        cursors = result["nextCursors"].clone();
        for row in list(&result, "entries") {
            let created = clock::date(required(row, "createdAt")?)?;
            if matches_opened(trigger, row, since, created) {
                fresh.push((created, row.clone()));
            }
            let stamp = if issue {
                created
            } else {
                clock::date(required(row, "updatedAt")?)?
            };
            if stamp < since {
                let id = if issue {
                    format!(
                        "{}:{}:{}:{}",
                        required(row, "projectId")?,
                        required(row, "tracker")?,
                        required(row, "host")?,
                        required(row, "scope")?
                    )
                } else {
                    format!(
                        "{}:{}:{}",
                        required(row, "projectId")?,
                        required(row, "host")?,
                        required(row, "repository")?
                    )
                };
                if let Some(map) = cursors.as_object_mut() {
                    map.remove(&id);
                }
            }
        }
        if cursors.as_object().is_none_or(|m| m.is_empty()) {
            break;
        }
        ensure!(!host.shutdown.is_cancelled(), "Stopping workflow service");
    }
    fresh.sort_by_key(|row| row.0);
    Ok(fresh.into_iter().map(|(_, row)| row).collect())
}

pub(super) fn start_opened(
    db: &Connection,
    defs: &[Value],
    timer: &mut Value,
    items: &[Value],
) -> Result<()> {
    for row in items {
        let key = format!(
            "trigger:{}:{}",
            required(timer, "id")?,
            required(row, "url")?
        );
        let input = json!({"workflow":{"name":timer["workflow"],"version":timer["version"]},"key":key,"payload":row});
        let new = id();
        match start(db, defs, &input, &new, None) {
            Ok(run_id) if run_id == new => {
                let mut doc = run(db, &new)?;
                journal::reference(&mut doc, reference(row, row)?, "");
                save(db, &doc)?;
            }
            Ok(_) => {}
            Err(e) => timer["error"] = json!(e.to_string()),
        }
        timer["since"] = row["createdAt"].clone();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opened_reconciles_ties_labels_and_repeated_pages() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE records(namespace TEXT,key TEXT,value TEXT,updated TEXT,PRIMARY KEY(namespace,key))").unwrap();
        let at = "2026-02-03T01:02:03Z";
        let since = clock::date(at).unwrap();
        let defs = [json!({"name":"triage","version":1})];
        let mut timer = json!({"id":"trigger","workflow":"triage","version":1,"since":at,"trigger":{"labels":["help","ready"]}});
        let mut entries = Vec::new();
        for (n, offset, labels) in [
            (1, -1, vec!["Help", "ready"]),
            (2, 0, vec!["ready"]),
            (3, 0, vec!["HELP", "ready"]),
            (4, 0, vec!["ready", "help"]),
        ] {
            let created = since + chrono::Duration::seconds(offset);
            let row = json!({"projectId":"project","tracker":"github","key":n.to_string(),"host":"github.com","scope":"owner/repo",
                "url":format!("https://github.com/owner/repo/issues/{n}"),"state":{"category":"closed"},"createdAt":clock::iso(created),
                "labels":labels.iter().map(|label|json!({"name":label})).collect::<Vec<_>>()});
            if matches_opened(&timer["trigger"], &row, since, created) {
                entries.push(row);
            }
        }
        assert_eq!(entries.len(), 2);
        for _ in 0..2 {
            start_opened(&db, &defs, &mut timer, &entries).unwrap();
        }
        let runs = records::list(&db, RUNS).unwrap();
        assert_eq!(runs.len(), 2);
        for run in runs {
            assert!(matches!(run["payload"]["key"].as_str(), Some("3" | "4")));
            assert_eq!(run["references"][0]["origin"], "trigger");
            assert_eq!(run["references"][0]["state"], "closed");
        }
    }

    #[test]
    fn ignores_optional_failures_and_waits_for_required_checks() {
        let mut detail = json!({"state":"open","checks":[{"required":true,"status":"pending"},{"required":true,"status":"failure"},{"status":"cancelled"}]});
        assert_eq!(standing(&detail)["checks"], "pending");
        detail["checks"][0]["status"] = json!("success");
        assert_eq!(standing(&detail)["checks"], "failing");
        detail["checks"][1]["placeholder"] = json!(true);
        assert_eq!(standing(&detail)["checks"], "passing");
        let mut state = json!({"options":{"until":"checks"}});
        let empty = json!({"checks":"none","state":"open"});
        assert!(!settled(&mut state, &empty, 1));
        assert!(!settled(&mut state, &empty, 120_000));
        assert!(settled(&mut state, &empty, 120_001));
        assert!(!settled(
            &mut state,
            &json!({"checks":"pending","state":"open"}),
            120_005
        ));
        assert!(!settled(&mut state, &empty, 120_010));
        assert!(settled(&mut state, &json!({"state":"closed"}), 120_011));
    }
}
