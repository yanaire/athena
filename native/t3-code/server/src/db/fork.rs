//! Fork history is a frozen view, never a link to a mutable provider session.
//! Only user-visible conversation text can cross the fork or merge boundary.
use super::*;

const LIMIT: usize = 64 * 1024;

fn stable_run<'a>(p: &'a Projection, point: &Value, side: bool) -> Result<Option<&'a Value>> {
    let row = match required(point, "type")? {
        "latest_stable" => p.rows("runs").iter().rev().find(|run| {
            matches!(
                run["status"].as_str(),
                Some("completed" | "interrupted" | "waiting")
            )
        }),
        "run" => Some(p.row("runs", required(point, "runId")?)?),
        "checkpoint" => {
            let checkpoint = p.row("checkpoints", required(point, "checkpointId")?)?;
            Some(p.row("runs", required(checkpoint, "runId")?)?)
        }
        _ => bail!("Unknown conversation boundary"),
    };
    if let Some(run) = row {
        ensure!(
            matches!(
                run["status"].as_str(),
                Some("completed" | "interrupted" | "waiting")
            ),
            "Wait for a stable turn before forking"
        );
    } else {
        ensure!(side, "No stable conversation to transfer");
    }
    Ok(row)
}

fn history(p: &Projection, limit: u64, include_ancestors: bool) -> (Vec<Value>, String) {
    let mut lines = Vec::new();
    let mut inherited = Vec::new();
    let mut n = 0;
    let mut bytes = 0;
    let since = p
        .rows("runs")
        .iter()
        .filter(|r| r["freshContext"] == true)
        .filter_map(|r| r["ordinal"].as_u64())
        .filter(|v| *v <= limit)
        .max()
        .unwrap_or_default();
    let ordinals = p
        .rows("runs")
        .iter()
        .filter_map(|r| Some((r["id"].as_str()?, r["ordinal"].as_u64()?)))
        .collect::<std::collections::HashMap<_, _>>();
    for visible in p.rows("visibleTurnItems").iter().rev() {
        let item = &visible["item"];
        if visible["visibility"] == "inherited" {
            if !include_ancestors || since > 0 {
                continue;
            }
        } else {
            let Some(&ordinal) = item["runId"].as_str().and_then(|id| ordinals.get(id)) else {
                continue;
            };
            if ordinal > limit || ordinal < since {
                continue;
            }
        }
        let role = match item["type"].as_str() {
            Some("user_message") => "user",
            Some("assistant_message") => "assistant",
            _ => continue,
        };
        let Some(body) = item["text"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if n < LIMIT {
            let text = &body[body.ceil_char_boundary(body.len().saturating_sub(LIMIT))..];
            let line = json!({"speaker":role,"text":text}).to_string();
            if n + line.len() < LIMIT {
                n += line.len() + 1;
                lines.push(line);
            } else {
                let len = (LIMIT - n).saturating_sub(64) / 6;
                if len > 0 {
                    lines.push(json!({"speaker":role,"text":&body[body.ceil_char_boundary(body.len().saturating_sub(len))..]}).to_string());
                }
                n = LIMIT;
            }
        }
        if include_ancestors && bytes < 4 * 1024 * 1024 {
            let mut copy = visible.clone();
            copy["visibility"] = json!("inherited");
            copy["item"]["streaming"] = json!(false);
            copy["item"]["attachments"] = json!([]);
            if let Some(map) = copy["item"].as_object_mut() {
                map.remove("context");
            }
            bytes += copy.to_string().len();
            inherited.push(copy);
        }
    }
    inherited.reverse();
    for (i, v) in inherited.iter_mut().enumerate() {
        v["position"] = json!(i);
    }
    lines.reverse();
    (inherited, lines.join("\n"))
}

impl Projection {
    pub fn transfer(db: &Connection, input: &Value, fork: bool) -> Result<()> {
        let from = required(input, "sourceThreadId")?;
        let to = required(input, "targetThreadId")?;
        ensure!(from != to, "Select a different target thread");
        let source = Self::load(db, from)?;
        let parent = &source.0["thread"];
        ensure!(
            !crate::peer::handoff::read_only(parent),
            "Cannot transfer context from a moved thread"
        );
        let side = fork && flag(input, "sideChat");
        ensure!(
            !side
                || parent["lineage"]["sideChat"] != true
                    && parent["lineage"]["relationshipToParent"] != "subagent"
                    && parent["delegatedFrom"].is_null(),
            "Side chats must start from a main thread"
        );
        let run = stable_run(&source, &input["sourcePoint"], side)?;
        let ordinal = run.and_then(|r| r["ordinal"].as_u64()).unwrap_or(0);
        let (visible, text) = history(&source, ordinal, fork);
        let at = now();
        let mut point = json!({"threadId":from});
        if let Some(row) = run {
            point["runId"] = row["id"].clone();
        }
        if let Some(checkpoint) = input["sourcePoint"].get("checkpointId") {
            point["checkpointId"] = checkpoint.clone();
        }
        let mut target = if fork {
            let mut fields = parent.clone();
            fields["title"] = json!(
                input["title"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!(
                        "{} · {}",
                        parent["title"].as_str().unwrap_or("Thread"),
                        if side { "사이드 채팅" } else { "분기" }
                    ))
            );
            fields["createdBy"] = input["createdBy"].clone();
            fields["creationSource"] = input["creationSource"].clone();
            let mut next = Self::new(to, required(parent, "projectId")?, &fields)?;
            let thread = &mut next.0["thread"];
            if let Some(origin) = parent.get("linkOrigin") {
                thread["linkOrigin"] = origin.clone();
            }
            thread["lineage"] = json!({"parentThreadId":from,"rootThreadId":parent["lineage"]["rootThreadId"],"relationshipToParent":"fork","sideChat":side});
            if let Some(row) = run {
                thread["forkedFrom"] = json!({"type":"run","threadId":from,"runId":row["id"]});
            }
            thread["pullRequests"] = parent["pullRequests"].clone();
            for link in thread["pullRequests"].as_array_mut().into_iter().flatten() {
                if let Some(map) = link.as_object_mut() {
                    map.remove("watch");
                }
            }
            next.0["visibleTurnItems"] = json!(visible);
            next
        } else {
            ensure!(
                parent["lineage"]["parentThreadId"] == to,
                "Only merge back into this fork's parent"
            );
            let target = Self::load(db, to)?;
            ensure!(
                target.0["thread"]["projectId"] == parent["projectId"]
                    && target.0["thread"]["archivedAt"].is_null(),
                "Invalid merge destination"
            );
            target
        };
        let base = if fork {
            Value::Null
        } else {
            source
                .rows("contextTransfers")
                .iter()
                .find(|t| t["type"] == "fork" && t["sourceThreadId"] == to)
                .context("Parent transfer not found")?["sourcePoint"]
                .clone()
        };
        let transfer = id();
        let source_provider = run
            .map(|r| &r["providerInstanceId"])
            .unwrap_or(&parent["providerInstanceId"]);
        for previous in target.rows_mut("contextTransfers") {
            if previous["type"] == "merge_back"
                && previous["status"] == "pending"
                && previous["sourceThreadId"] == from
            {
                previous["status"] = json!("superseded");
                previous["updatedAt"] = json!(at);
            }
        }
        target.add("contextTransfers",json!({"id":transfer,"type":if fork{"fork"}else{"merge_back"},
            "sourceThreadId":from,"targetThreadId":to,"sourcePoint":point,"basePoint":base,
            "sourceProviderInstanceId":source_provider,"targetProviderInstanceId":target.0["thread"]["providerInstanceId"],
            "targetRunId":null,"status":"pending","resolution":null,"createdBy":input["createdBy"].as_str().unwrap_or("user"),
            "error":null,"createdAt":at,"updatedAt":at,"consumedAt":null}));
        records::put(
            db,
            "thread-transfer",
            &transfer,
            &json!({"text":text,"ordinal":ordinal}),
        )?;
        if fork {
            target.insert(db)?;
        } else {
            target.save(db)?;
        }
        Ok(())
    }

    pub fn transfer_context(
        &mut self,
        db: &Connection,
        run: &str,
        restarting: bool,
        intent: &mut Value,
    ) -> Result<()> {
        let mut remaining = LIMIT;
        let mut excerpts = vec![];
        let fresh = self
            .rows("runs")
            .iter()
            .filter(|r| r["freshContext"] == true && r["startedAt"].is_string())
            .filter_map(|r| r["startedAt"].as_str())
            .max()
            .unwrap_or("")
            .to_owned();
        for transfer in self.rows_mut("contextTransfers").iter_mut().rev() {
            if !matches!(transfer["type"].as_str(), Some("merge_back" | "fork")) {
                continue;
            }
            let pending = transfer["status"] == "pending" && transfer["targetRunId"].is_null();
            if intent["fresh"] == true {
                if pending {
                    transfer["status"] = json!("superseded");
                }
                continue;
            }
            if !pending
                && !(restarting
                    && transfer["status"] == "consumed"
                    && transfer["createdAt"]
                        .as_str()
                        .is_some_and(|v| v > fresh.as_str()))
            {
                continue;
            }
            let Some(record) = records::read(db, "thread-transfer", required(transfer, "id")?)?
            else {
                continue;
            };
            let body = record["text"].as_str().unwrap_or("");
            if body.len() > remaining {
                break;
            }
            if pending {
                transfer["targetRunId"] = json!(run);
            }
            if !body.is_empty() {
                excerpts.push(body.to_string());
                remaining -= body.len();
            }
        }
        if !excerpts.is_empty() {
            excerpts.reverse();
            intent["transferredContext"] = json!(excerpts.join("\n"));
        }
        Ok(())
    }

    pub fn complete_transfers(&mut self, run: &str, status: &str) {
        let at = now();
        for transfer in self.rows_mut("contextTransfers") {
            if transfer["targetRunId"] != run || transfer["status"] != "pending" {
                continue;
            }
            if status == "completed" {
                transfer["status"] = json!("consumed");
                transfer["consumedAt"] = json!(at);
            } else {
                transfer["targetRunId"] = Value::Null;
            }
            transfer["updatedAt"] = json!(at);
        }
    }

    pub fn cascade_side_chats(&self, db: &Connection, kind: &str) -> Result<()> {
        let owner = required(&self.0["thread"], "id")?;
        let mut query=db.prepare("SELECT id FROM threads WHERE summary->>'lineage' IS NOT NULL AND
            json_extract(summary,'$.lineage.parentThreadId')=? AND json_extract(summary,'$.lineage.sideChat')=1 AND summary->>'deletedAt' IS NULL")?;
        let ids = query
            .query_map([owner], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            let mut child = Self::load(db, &id)?;
            ensure!(
                !child
                    .rows("runs")
                    .iter()
                    .any(|r| r["completedAt"].is_null()),
                "Stop active side chats first"
            );
            let field = if kind == "thread.delete" {
                "deletedAt"
            } else {
                "archivedAt"
            };
            child.0["thread"][field] = if kind == "thread.unarchive" {
                Value::Null
            } else {
                json!(now())
            };
            child.save(db)?;
        }
        Ok(())
    }
}
