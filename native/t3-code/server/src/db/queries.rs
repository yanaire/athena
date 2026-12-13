//! Read-only T3 timeline queries. Return the cursor of the same SQLite view
//! as the rows, including when a search has no matches.
use super::{Database, Projection, sequence, turns::values};
use crate::{flag, required};
use anyhow::{Context, Result, bail, ensure};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn matcher(input: &Value) -> Result<Regex> {
    let query = required(input, "query")?.trim();
    ensure!(query.len() <= 4096, "Query is too long");
    Ok(RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()?)
}

fn eligible(input: &Value, thread: &Value) -> bool {
    input["projectIds"]
        .as_array()
        .is_none_or(|ids| ids.contains(&thread["projectId"]))
}

fn find_in_thread(p: &Projection, input: &Value, seq: i64) -> Result<Value> {
    let regex = matcher(input)?;
    let mut nav = Vec::new();
    let mut total = 0_i64;
    let mut current = input["index"].as_i64().unwrap_or(0);
    for m in p.rows("messages") {
        let count = regex
            .find_iter(m["text"].as_str().unwrap_or_default())
            .count() as i64;
        if count == 0 {
            continue;
        }
        if m["id"] == input["start"]["entryId"] {
            current = total
                + input["start"]["occurrence"]
                    .as_i64()
                    .unwrap_or_default()
                    .clamp(0, count - 1);
        }
        nav.push(json!({"entryId":m["id"],"runId":m["runId"],"startIndex":total,"count":count}));
        total += count;
    }
    let index = if total == 0 {
        0
    } else {
        current
            .saturating_add(input["offset"].as_i64().unwrap_or(0))
            .rem_euclid(total)
    };
    let active=nav.iter().rev().find(|r|r["startIndex"].as_i64().unwrap_or_default()<=index)
        .map(|r|json!({"entryId":r["entryId"],"runId":r["runId"],"occurrence":index-r["startIndex"].as_i64().unwrap()}));
    Ok(
        json!({"snapshotSequence":seq,"complete":true,"totalMatches":total,"match":active,
        "activeIndex":index,"navigation":nav}),
    )
}

impl Database {
    pub fn search_threads(&self, input: &Value) -> Result<Value> {
        self.search_matching_threads(input, |_| true, |_| true)
    }

    // The app's global picker lists conversations, not nested work or moved copies.
    // Keep MCP's separate search contract and single-thread history unchanged.
    pub fn search_listed_threads(&self, input: &Value) -> Result<Value> {
        self.search_matching_threads(
            input,
            |thread| {
                crate::awareness::listed(thread)
                    && !thread["delegatedFrom"].is_object()
                    && thread["handoff"]["state"] != "departed"
            },
            // A partial answer may still change. Earlier finished text stays searchable.
            |message| !flag(message, "streaming"),
        )
    }

    fn search_matching_threads(
        &self,
        input: &Value,
        include_thread: fn(&Value) -> bool,
        include_message: fn(&Value) -> bool,
    ) -> Result<Value> {
        let regex = matcher(input)?;
        let limit = input["limit"].as_u64().unwrap_or(50).min(200) as usize;
        self.read(|db|{
            let mut stmt=db.prepare("SELECT summary,threads.data->'messages' FROM threads JOIN projects ON projects.id=threads.project
                WHERE summary->>'deletedAt' IS NULL AND summary->>'archivedAt' IS NULL
                    AND projects.data->>'deletedAt' IS NULL ORDER BY summary->>'updatedAt' DESC")?;
            let mut rows=stmt.query([])?;
            let mut threads=Vec::new();
            let mut matches=Vec::new();
            while let Some(row)=rows.next()?{
                let summary:Value=serde_json::from_str(&row.get::<_,String>(0)?)?;
                if !eligible(input,&summary) || !include_thread(&summary) { continue; }
                let title=required(&summary,"title")?;
                let title_match=regex.is_match(title);
                let mut hit=false;
                if !flag(input,"titlesOnly") {
                    let messages:Vec<Value>=serde_json::from_str(&row.get::<_,String>(1)?)?;
                    for m in messages.iter().rev().filter(|m|m["role"]=="user"||m["role"]=="assistant"){
                        if !include_message(m) { continue; }
                        let body=m["text"].as_str().unwrap_or_default();
                        let Some(found)=regex.find(body)else{continue;};
                        let start=body.ceil_char_boundary(found.start().saturating_sub(80));
                        let excerpt=body[start..].chars().take(240).collect::<String>();
                        matches.push(json!({"threadId":summary["id"],"projectId":summary["projectId"],"source":m["role"],
                            "snippet":excerpt,"messageCreatedAt":m["createdAt"],"messageId":m["id"],
                            "hits":regex.find_iter(body).count()}));
                        hit=true;
                        break;
                    }
                }
                if title_match||hit {threads.push(summary);}
                if threads.len()>=limit{break;}
            }
            Ok(json!({"matches":matches,"threads":threads,"snapshotSequence":sequence(db)?}))
        })
    }

    pub fn query_thread(&self, method: &str, input: &Value) -> Result<Value> {
        self.read(|db| {
            let p = Projection::load(db, required(input, "threadId")?)?;
            match method {
                "orchestration.searchThread" | "orchestration.searchThreadStream" => {
                    find_in_thread(&p, input, sequence(db)?)
                }
                "orchestration.getTurnItem" => {
                    Ok(json!({"item":p.row("turnItems",required(input,"itemId")?)?}))
                }
                "orchestration.subscribeCommandOutput" => {
                    let item = p.row("turnItems", required(input, "itemId")?)?;
                    Ok(
                        json!({"kind":"replace","text":item["output"].as_str().unwrap_or_default(),
                        "truncated":false,"running":item["completedAt"].is_null()}),
                    )
                }
                "orchestration.getNativeChildWork" => Ok(json!({"children":[]})),
                _ => bail!("Unknown timeline query"),
            }
        })
    }

    pub fn query_shell(&self, method: &str, input: &Value) -> Result<Value> {
        let shell = self.shell(false)?;
        let threads = values(&shell, "threads");
        let seq = &shell["snapshotSequence"];
        match method {
            "orchestration.getThreadTitles" | "orchestration.getThreadLinkMetadata" => {
                let ids = input["threadIds"]
                    .as_array()
                    .context("Expected thread IDs")?;
                let mut out = json!({});
                for row in threads {
                    if ids.contains(&row["id"]) {
                        out[required(row, "id")?] = if method.ends_with("Titles") {
                            row["title"].clone()
                        } else {
                            json!({"title":row["title"],"projectId":row["projectId"]})
                        };
                    }
                }
                Ok(out)
            }
            "orchestration.getThreadFamily" => {
                let row = threads
                    .iter()
                    .find(|r| r["id"] == input["threadId"])
                    .context("Unknown thread")?;
                let family: Vec<_> = threads
                    .iter()
                    .filter(|r| r["lineage"]["rootThreadId"] == row["lineage"]["rootThreadId"])
                    .collect();
                Ok(json!({"threads":family,"snapshotSequence":seq}))
            }
            "orchestration.getWorktreeThreadIds" => {
                let path = required(input, "worktreePath")?;
                let ids: Vec<_> = threads
                    .iter()
                    .filter(|r| r["worktreePath"] == path)
                    .map(|r| &r["id"])
                    .collect();
                Ok(json!({"threadIds":ids}))
            }
            "orchestration.getOlderSettledThreads" => {
                let before = required(&input["before"], "settledAt")?;
                let limit = input["limit"].as_u64().unwrap_or(50).min(50) as usize;
                let mut counts = BTreeMap::<String, usize>::new();
                let mut rows = Vec::new();
                for row in threads.iter().filter(|r| eligible(input, r)) {
                    // Match ProjectionStore.listOlderSettledThreads before both counts and
                    // pagination. The home list applies its own workflow-step filter later.
                    if row["settledOverride"] != "settled"
                        || row["lineage"]["relationshipToParent"] == "subagent"
                        || row["lineage"]["sideChat"] == true
                        || row["delegatedFrom"].is_object()
                    {
                        continue;
                    }
                    let Some(at) = row["settledAt"].as_str() else {
                        continue;
                    };
                    if at > before
                        || (at == before
                            && input["before"]["threadId"]
                                .as_str()
                                .is_none_or(|id| row["id"].as_str().unwrap_or("") <= id))
                    {
                        continue;
                    }
                    if limit == 0 {
                        *counts
                            .entry(required(row, "projectId")?.to_string())
                            .or_default() += 1;
                    } else {
                        rows.push(row);
                    }
                }
                rows.sort_by(|a, b| {
                    b["settledAt"]
                        .as_str()
                        .cmp(&a["settledAt"].as_str())
                        .then(a["id"].as_str().cmp(&b["id"].as_str()))
                });
                rows.truncate(limit);
                let counts: Vec<_> = counts
                    .into_iter()
                    .map(|(key, n)| json!({"projectId":key,"count":n}))
                    .collect();
                Ok(json!({"threads":rows,"snapshotSequence":seq,"counts":counts}))
            }
            _ => bail!("Unknown shell query"),
        }
    }
}
