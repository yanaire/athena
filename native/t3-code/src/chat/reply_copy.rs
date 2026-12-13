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
                // A blank or streaming tail still supersedes a previous answer.
                last.insert(key, index);
            }
            _ => {}
        }
    }
    for (key, index) in last {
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
        result[index] = Some(Id::new((
            "terminal-reply-copy",
            environment,
            thread,
            generation,
            row,
            s(item, "runId"),
            s(item, "messageId"),
            s(item, "updatedAt"),
        )));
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
