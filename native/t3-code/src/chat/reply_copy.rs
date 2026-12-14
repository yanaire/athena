//! MessageCopyButton belongs to the terminal, synchronous answer of a
//! settled visual response, not to a partial token or an earlier attempt.
use super::{Value, rows, s};
use egui::Id;
use std::collections::{HashMap, HashSet};

#[derive(Hash, PartialEq, Eq)]
enum Response<'a> {
    Run(&'a str),
    Legacy(usize),
}

fn settled(run: &Value) -> bool {
    run["completedAt"]
        .as_str()
        .is_some_and(|at| !at.trim().is_empty())
        && matches!(
            s(run, "status"),
            "completed" | "interrupted" | "failed" | "cancelled"
        )
}

// The standard path needs no additional indices. Only check a *settled* blank
// tail for the native worker shape. Never infer an attachment-free answer from
// turnItems alone: Projection::assistant puts attachments on messages.
type Index<'a> = HashMap<&'a str, Option<&'a Value>>;

fn unique<'a>(rows: &'a [Value], key: &str) -> Index<'a> {
    let mut by_key = HashMap::new();
    for row in rows {
        let id = s(row, key);
        if !id.trim().is_empty() {
            by_key
                .entry(id)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(row));
        }
    }
    by_key
}

struct Evidence<'a> {
    runs: Index<'a>,
    attempts: Index<'a>,
    by_run: Index<'a>,
    sessions: Index<'a>,
    nodes: Index<'a>,
    messages: Index<'a>,
    owners: Index<'a>,
}

impl<'a> Evidence<'a> {
    fn new(detail: &'a Value) -> Self {
        Self {
            runs: unique(rows(detail, "runs"), "id"),
            attempts: unique(rows(detail, "attempts"), "id"),
            by_run: unique(rows(detail, "attempts"), "runId"),
            sessions: unique(rows(detail, "providerSessions"), "id"),
            nodes: unique(rows(detail, "nodes"), "id"),
            messages: unique(rows(detail, "messages"), "id"),
            owners: unique(rows(detail, "turnItems"), "messageId"),
        }
    }

    // Projection::enqueue creates the user item before there is a bound
    // session. Its providerThreadId can be null and streaming can be absent.
    fn direct_prompt(
        &self,
        prompt: &Value,
        run: &Value,
        duplicates: &HashSet<&str>,
    ) -> Option<&'a Value> {
        let id = s(prompt, "id");
        let mid = s(run, "userMessageId");
        let msg = (*self.messages.get(mid)?)?;
        let text = msg["text"].as_str()?;
        let first = run["ordinal"]
            .as_u64()?
            .checked_mul(1_000_000)?
            .checked_add(1)?;
        (prompt["type"] == "user_message"
            && prompt["inputIntent"] == "turn_start"
            && prompt["status"] == "completed"
            && settled(prompt)
            && !id.trim().is_empty()
            && !duplicates.contains(id)
            && prompt["messageId"] == mid
            && self.owners.get(mid)?.is_some()
            && prompt["ordinal"] == first
            && prompt["freshContext"] == false
            && prompt["parentItemId"].is_null()
            && msg["role"] == "user"
            && msg["streaming"] == false
            && !text.trim().is_empty()
            && prompt["text"] == text
            && !s(msg, "createdAt").trim().is_empty()
            && msg["createdAt"] == run["requestedAt"]
            && msg["updatedAt"] == msg["createdAt"]
            && !s(prompt, "updatedAt").trim().is_empty()
            && [prompt, msg].into_iter().all(|v| {
                v["createdBy"] == "user"
                    && v["creationSource"] == "web"
                    && v["threadId"] == run["threadId"]
                    && v["nodeId"] == run["rootNodeId"]
                    && v["runId"] == run["id"]
                    && v["attachments"].as_array().is_some_and(Vec::is_empty)
                    && v.get("role").is_none_or(|r| r == "user")
                    && v.get("inputIntent").is_none_or(|i| i == "turn_start")
                    && v.get("streaming").is_none_or(|s| s == false)
                    && (v["providerThreadId"].is_null()
                        || v["providerThreadId"] == run["providerThreadId"])
                    && ["attemptId", "runAttemptId"]
                        .iter()
                        .all(|k| v[*k].is_null() || v[*k] == run["activeAttemptId"])
                    && [
                        "context",
                        "scheduledTaskId",
                        "linkedSender",
                        "senderThreadId",
                        "failure",
                        "delivery",
                        "watchEvent",
                        "workflowStep",
                    ]
                    .iter()
                    .all(|k| v[*k].is_null())
            }))
        .then_some(msg)
    }

    // A visual boundary alone might be an automated notice or a restart.
    // Check only the single, directly adjacent predecessor. Never infer
    // continuity from the chosen model, or remember a decision between frames.
    fn direct_followup(
        &self,
        detail: &Value,
        span: std::ops::RangeInclusive<usize>,
        env: &str,
        generation: u64,
        duplicates: &HashSet<&str>,
    ) -> Option<()> {
        let items = rows(detail, "turnItems");
        let tail = *span.end();
        let prompt = items.get(tail + 1)?;
        let previous = (*self.runs.get(s(&items[tail], "runId"))?)?;
        let rid = s(prompt, "runId");
        let run = (*self.runs.get(rid)?)?;
        let msg = self.direct_prompt(prompt, run, duplicates)?;
        let n = previous["ordinal"].as_u64()?;
        let next = n.checked_add(1)?;
        if n == 0
            || run["ordinal"] != next
            || run["queueHeld"] != false
            || run["freshContext"] != false
            || !run["contextHandoffId"].is_null()
            || rows(detail, "runs").iter().any(|r| {
                r["id"] != rid
                    && (!settled(r)
                        || r["userMessageId"] == msg["id"]
                        || r["ordinal"]
                            .as_u64()
                            .is_none_or(|o| o > n || o == n && r["id"] != previous["id"]))
            })
            || items[..=tail]
                .iter()
                .any(|v| v["runId"] == rid || v["ordinal"] == prompt["ordinal"])
        {
            return None;
        }

        // Projection::bind_session leaves the previous session stopped and
        // rebinds the shared provider thread to this run's initial attempt.
        let thread = &detail["thread"];
        let tid = s(thread, "id");
        let account = s(thread, "providerInstanceId");
        let native = s(thread, "activeProviderThreadId");
        let root = s(run, "rootNodeId");
        let node = (*self.nodes.get(root)?)?;
        let aid = s(run, "activeAttemptId");
        let attempt = (*self.by_run.get(rid)?)?;
        let session = (*self.sessions.get(aid)?)?;
        let old_session = (*self.sessions.get(s(previous, "activeAttemptId"))?)?;
        let turn = s(attempt, "providerTurnId");
        let driver = s(session, "driver");
        let one = |table: &str, id: &str| {
            let mut iter = rows(detail, table).iter().filter(|v| v["id"] == id);
            let row = iter.next()?;
            (!id.trim().is_empty() && iter.next().is_none()).then_some(row)
        };
        let binding = one("providerThreads", native)?;
        let active = one("providerTurns", turn)?;
        let running = |v: &Value| {
            v["status"] == "running"
                && v.get("completedAt") == Some(&Value::Null)
                && v["providerThreadId"] == native
                && !s(v, "startedAt").trim().is_empty()
        };
        if ![run, attempt, node, active].into_iter().all(running)
            || run["threadId"] != tid
            || run["modelSelection"]["instanceId"] != account
            || ![run, attempt, session, binding]
                .into_iter()
                .all(|v| v["providerInstanceId"] == account)
            || attempt["id"] != aid
            || self.attempts.get(aid)?.is_none()
            || attempt["attemptOrdinal"] != 1
            || attempt["reason"] != "initial"
            || attempt["rootNodeId"] != root
            || node["threadId"] != tid
            || node["runId"] != rid
            || node["kind"] != "root_turn"
            || node["rootNodeId"] != root
            || !node["parentNodeId"].is_null()
            || !node["runtimeRequestId"].is_null()
            || node["providerTurnId"] != turn
            || active["runAttemptId"] != aid
            || active["nodeId"] != root
            || active["ordinal"] != next
            || session["status"] != "running"
            || driver.trim().is_empty()
            || old_session["driver"] != driver
            || binding["appThreadId"] != tid
            || binding["driver"] != driver
            || binding["providerSessionId"] != aid
            || binding["status"] != "active"
            || binding["lastRunOrdinal"] != next
        {
            return None;
        }

        let current = |v: &Value| v.get("generation").is_none_or(|id| id == generation);
        let local = |v: &Value| {
            v.get("threadId").is_none_or(|id| id == tid)
                && v.get("sourceThreadId").is_none_or(|id| id == tid)
                && v.get("environmentId").is_none_or(|id| id == env)
                && v.get("projectId")
                    .is_none_or(|id| id == &thread["projectId"])
                && current(v)
                && v.get("providerInstanceId").is_none_or(|id| id == account)
                && v["context"]["guest"].is_null()
        };
        for v in &items[span] {
            let message = (*self.messages.get(s(v, "messageId"))?)?;
            if !current(v) || !current(message) {
                return None;
            }
        }
        (thread["lineage"]["workflowStep"] != true
            && thread["lineage"]["sideChat"] != true
            && [
                detail,
                thread,
                previous,
                old_session,
                prompt,
                msg,
                run,
                node,
                attempt,
                session,
                binding,
                active,
            ]
            .into_iter()
            .all(local)
            && items[tail + 2..].iter().all(|v| {
                v["runId"] == rid
                    && local(v)
                    && v["ordinal"] != prompt["ordinal"]
                    && !matches!(s(v, "type"), "" | "user_message" | "notification")
            }))
        .then_some(())
    }

    fn previous(
        &self,
        detail: &Value,
        env: &str,
        tail: usize,
        duplicates: &HashSet<&str>,
    ) -> Option<(usize, Id)> {
        let items = rows(detail, "turnItems");
        let thread = &detail["thread"];
        let project = s(thread, "projectId");
        let tid = s(thread, "id");
        let rid = s(&items[tail], "runId");
        let run = (*self.runs.get(rid)?)?;
        let aid = s(run, "activeAttemptId");
        let attempt = (*self.by_run.get(rid)?)?;
        let session = (*self.sessions.get(aid)?)?;
        let root = s(run, "rootNodeId");
        let node = (*self.nodes.get(root)?)?;
        let account = s(run, "providerInstanceId");
        let native = s(run, "providerThreadId");
        let owned = |v: &Value| {
            v.get("threadId").is_none_or(|id| id == tid)
                && v.get("environmentId").is_none_or(|id| id == env)
                && v.get("projectId").is_none_or(|id| id == project)
                && v.get("sourceThreadId").is_none_or(|id| id == tid)
                && v.get("providerInstanceId").is_none_or(|id| id == account)
                && v["context"]["guest"].is_null()
        };
        let completed = |v: &Value| v["status"] == "completed" && settled(v);
        if project.trim().is_empty()
            || account.trim().is_empty()
            || native.trim().is_empty()
            || ![thread, run, attempt, session, node].into_iter().all(owned)
            || ![run, attempt, node].into_iter().all(completed)
            || !thread["handoff"].is_null()
            || !thread["guestShare"].is_null()
            || !thread["deletedAt"].is_null()
            || !thread["archivedAt"].is_null()
            || thread["providerInstanceId"] != account
            || thread["activeProviderThreadId"] != native
            || thread["modelSelection"]["instanceId"] != account
            || run["threadId"] != tid
            || run["modelSelection"]["instanceId"] != account
            || attempt["id"] != aid
            || self.attempts.get(aid)?.is_none()
            || attempt["attemptOrdinal"] != 1
            || attempt["reason"] != "initial"
            || attempt["rootNodeId"] != root
            || attempt["providerThreadId"] != native
            || attempt["providerInstanceId"] != account
            || session["providerInstanceId"] != account
            || session["status"] != "stopped"
            || s(session, "driver").trim().is_empty()
            || node["kind"] != "root_turn"
            || node["rootNodeId"] != root
            || !node["parentNodeId"].is_null()
            || !node["runtimeRequestId"].is_null()
            || node["threadId"] != tid
            || node["runId"] != rid
            || node["providerThreadId"] != native
            || s(node, "providerTurnId").trim().is_empty()
            || node["providerTurnId"] != attempt["providerTurnId"]
        {
            return None;
        }

        // Only cross consecutive, proven empty siblings on this root. A gap,
        // tool, steer, unrelated row or unknown source ends the evidence.
        let mut ordinal = items[tail]["ordinal"].as_u64()?;
        let mut owner = Id::new(("before-blank-tail", project, account, native, root, aid));
        for i in (0..=tail).rev() {
            let item = &items[i];
            let mid = s(item, "messageId");
            let id = s(item, "id");
            let message = (*self.messages.get(mid)?)?;
            let text = item["text"].as_str()?;
            if item["type"] != "assistant_message"
                || !completed(item)
                || ordinal == 0
                || item["ordinal"] != ordinal
                || id.trim().is_empty()
                || duplicates.contains(id)
                || self.owners.get(mid)?.is_none()
                || s(item, "updatedAt").trim().is_empty()
                || item["providerThreadId"] != native
                || !item["parentItemId"].is_null()
                || !item["providerTurnId"].is_null()
                || message["createdBy"] != "agent"
                || message["role"] != "assistant"
                || message["creationSource"] != "provider"
                || message["text"] != text
                || item.get("creationSource").is_some_and(|c| c != "provider")
                || item.get("createdBy").is_some_and(|u| u != "agent")
                || item.get("role").is_some_and(|r| r != "assistant")
                || !message["attachments"].as_array()?.is_empty()
                || item
                    .get("attachments")
                    .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
                || ![item, message].into_iter().all(|v| {
                    owned(v)
                        && v["threadId"] == tid
                        && v["nodeId"] == root
                        && v["runId"] == rid
                        && v["streaming"] == false
                        && v.get("delivery").is_none()
                        && v["failure"].is_null()
                        && v["phase"].is_null()
                        && v.get("providerThreadId").is_none_or(|id| id == native)
                        && ["attemptId", "runAttemptId"]
                            .iter()
                            .all(|key| v[*key].is_null() || v[*key] == aid)
                        && ["truncated", "detailOmitted", "outputOmitted"]
                            .iter()
                            .all(|key| v.get(*key).is_none_or(|v| v == false))
                })
            {
                return None;
            }
            owner = owner.with((id, mid, ordinal, s(item, "updatedAt")));
            if !text.as_bytes().iter().all(u8::is_ascii_whitespace) {
                return (i < tail
                    && text.contains(|ch: char| !ch.is_whitespace() && ch != '\u{feff}'))
                .then_some((i, owner));
            }
            ordinal = ordinal.checked_sub(1)?;
        }
        None
    }
}

pub(super) fn targets(
    detail: &Value,
    environment: &str,
    thread: &str,
    generation: u64,
) -> Vec<Option<Id>> {
    let items = rows(detail, "turnItems");
    let mut result = vec![None; items.len()];
    if environment.trim().is_empty() || thread.trim().is_empty() || detail["thread"]["id"] != thread
    {
        return result;
    }
    let mut states = HashMap::new();
    let mut working = false;
    for run in rows(detail, "runs") {
        let key = s(run, "id");
        let done = settled(run);
        // A queue waiting behind a finished answer does not make it stream again.
        working |= !done && s(run, "status") != "queued";
        let owned = run["threadId"].is_null() || run["threadId"] == thread;
        if !key.trim().is_empty() {
            states
                .entry(key)
                .and_modify(|ok| *ok = false)
                .or_insert(done && owned);
        }
    }
    let mut seen = HashSet::new();
    let mut duplicates = HashSet::new();
    let mut segment = 0;
    let mut live_from = 0;
    let mut last = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        let id = s(item, "id");
        if !seen.insert(id) {
            duplicates.insert(id);
        }
        match s(item, "type") {
            "user_message" => {
                segment += 1;
                if !matches!(
                    s(item, "inputIntent"),
                    "steer" | "promoted_queued_to_steer" | "queued_turn"
                ) {
                    live_from = index + 1;
                }
            }
            "notification" => live_from = index + 1,
            "assistant_message" if item["delivery"] != "async" => {
                let key = match item["runId"].as_str().filter(|id| !id.is_empty()) {
                    Some(id) => Response::Run(id),
                    None => Response::Legacy(segment),
                };
                // Keep the terminal row until its identity and run are known.
                last.insert(key, index);
            }
            _ => {}
        }
    }
    let mut evidence = None;
    for (key, index) in last {
        // Do not shorten a stream, a legacy response, or an uncertain tail.
        let recovered = if (!working || index + 2 == live_from)
            && index > 0
            && matches!(key, Response::Run(_))
            && items[index]["streaming"] == false
            && items[index]["text"]
                .as_str()
                .is_some_and(|t| t.trim().is_empty())
        {
            let proof = evidence.get_or_insert_with(|| Evidence::new(detail));
            proof
                .previous(detail, environment, index, &duplicates)
                .filter(|&(source, _)| {
                    !working
                        || proof
                            .direct_followup(
                                detail,
                                source..=index,
                                environment,
                                generation,
                                &duplicates,
                            )
                            .is_some()
                })
        } else {
            None
        };
        let index = recovered.map_or(index, |(source, _)| source);
        let item = &items[index];
        let row = s(item, "id");
        let ended = match key {
            Response::Run(id) => states.get(id) == Some(&true),
            Response::Legacy(_) => item["runId"].is_null() && !working,
        };
        if !ended
            || (working && index >= live_from)
            || item["streaming"] != false
            || s(item, "text").trim().is_empty()
            || row.trim().is_empty()
            || duplicates.contains(row)
            || (!item["threadId"].is_null() && item["threadId"] != thread)
        {
            continue;
        }
        let target = Id::new((
            "terminal-reply-copy",
            environment,
            thread,
            generation,
            row,
            s(item, "runId"),
            s(item, "messageId"),
            s(item, "updatedAt"),
        ));
        // A press may not cross a changed or removed suffix.
        result[index] = Some(recovered.map_or(target, |(_, stamp)| target.with(stamp)));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(id: &str) -> Value {
        json!({"id":id,"type":"assistant_message","runId":"a","streaming":false,"text":" first\n한국어 "})
    }
    fn sample() -> Value {
        json!({"thread":{"id":"thread"},"runs":[{"id":"a","threadId":"thread","status":"completed","completedAt":"done"}],
        "turnItems":[answer("first"),answer("tail")]})
    }
    fn visible(v: &Value) -> Vec<usize> {
        targets(v, "env", "thread", 1)
            .into_iter()
            .enumerate()
            .filter_map(|(i, o)| o.map(|_| i))
            .collect()
    }

    #[test]
    fn the_last_non_async_answer_owns_copy_even_if_it_cannot_be_copied() {
        let mut v = sample();
        assert_eq!(visible(&v), [1]);
        v["turnItems"][1]["delivery"] = json!("async");
        assert_eq!(visible(&v), [0]);
        v["turnItems"][1]["delivery"] = Value::Null;
        v["turnItems"][1]["streaming"] = json!(true);
        assert!(visible(&v).is_empty());
        v["turnItems"][1]["streaming"] = json!(false);
        v["turnItems"][1]["text"] = json!(" \n ");
        assert!(visible(&v).is_empty());
    }

    #[test]
    fn a_final_item_cannot_publish_before_its_turn_or_a_promptless_restart_settles() {
        let mut v = sample();
        for status in [
            "running",
            "starting",
            "waiting",
            "preparing",
            "queued",
            "unknown",
        ] {
            v["runs"][0]["status"] = json!(status);
            assert!(visible(&v).is_empty());
        }
        v["runs"][0]["status"] = json!("interrupted");
        assert_eq!(visible(&v), [1]);
        v["runs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"b","status":"queued"}));
        assert_eq!(visible(&v), [1]);
        v["runs"][1]["status"] = json!("running");
        assert!(visible(&v).is_empty());
        v["turnItems"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"user_message","id":"steer","inputIntent":"steer"}));
        assert!(visible(&v).is_empty());
        v["turnItems"][2]["inputIntent"] = json!("turn_start");
        assert_eq!(visible(&v), [1]);
    }

    #[test]
    fn originals_are_not_retargeted_to_ambiguous_rows_or_other_visits() {
        let mut v = sample();
        let id = targets(&v, "env", "thread", 1)[1].unwrap();
        assert_ne!(Some(id), targets(&v, "env", "thread", 2)[1]);
        assert!(targets(&v, "env", "other", 1).iter().all(Option::is_none));
        v["turnItems"][1]["updatedAt"] = json!("later");
        assert_ne!(Some(id), targets(&v, "env", "thread", 1)[1]);
        v["turnItems"][1]["id"] = json!("first");
        assert!(visible(&v).is_empty());
        let mut v = sample();
        v["runs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"a","status":"completed","completedAt":"done"}));
        assert!(visible(&v).is_empty());
    }

    #[test]
    fn legacy_answers_are_grouped_between_user_messages() {
        let mut v = sample();
        v["turnItems"] =
            json!([answer("a"),answer("b"),{"type":"user_message","id":"c"},answer("d")]);
        for item in v["turnItems"].as_array_mut().unwrap() {
            item["runId"] = Value::Null;
        }
        assert_eq!(visible(&v), [1, 3]);
    }
}

#[cfg(test)]
mod tail_tests;
