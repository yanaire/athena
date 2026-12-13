//! Desktop drafts share one window record, but each thread must recover independently.
use super::Draft;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

// A missing window record can also mean a restart before the first save.
// Only the database knows if it created a new thread for this boot.
pub(super) fn created_for_window(initial: &Value, saved: &Value) -> bool {
    initial["bootstrapThreadCreated"] == true
        && !super::s(initial, "bootstrapThreadId").trim().is_empty()
        && super::s(saved, "thread").is_empty()
}

pub(super) fn restore(saved: &Value) -> HashMap<String, Draft> {
    let Some(entries) = saved.as_object() else {
        return HashMap::new();
    };
    entries
        .iter()
        .filter_map(|(id, raw)| {
            Draft::deserialize(raw)
                .ok()
                .map(|draft| (id.clone(), draft))
        })
        .collect()
}

// A blank editor for an unreadable entry isn't a request to delete that entry.
// Keep it only on disk and only until a replacement for the same thread is saved.
// A readable draft missing from the next snapshot was cleared and stays cleared.
pub(super) fn preserve_unreadable(saved: &Value, outgoing: &mut Value) {
    let (Some(previous), Some(next)) = (saved.as_object(), outgoing.as_object_mut()) else {
        return;
    };
    for (id, raw) in previous {
        if !next.contains_key(id) && Draft::deserialize(raw).is_err() {
            next.insert(id.clone(), raw.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_an_explicitly_created_thread_may_start_on_the_draft_screen() {
        let created = json!({"bootstrapThreadCreated":true,"bootstrapThreadId":"new"});
        assert!(created_for_window(&created, &json!({})));
        assert!(created_for_window(&created, &json!({"thread":""})));
        for initial in [
            json!({"bootstrapThreadCreated":false,"bootstrapThreadId":"existing"}),
            json!({"bootstrapThreadId":"existing"}),
            json!({"bootstrapThreadCreated":true}),
            json!({"bootstrapThreadCreated":true,"bootstrapThreadId":"  "}),
            json!({}),
        ] {
            assert!(!created_for_window(&initial, &json!({})));
        }
        assert!(!created_for_window(&created, &json!({"thread":"saved"})));
    }

    #[test]
    fn one_bad_entry_does_not_erase_text_or_attachments_on_reopen() {
        for bad in [
            Value::Null,
            json!("not a draft"),
            json!({"text":42,"attachments":[]}),
            json!({"text":"미완성","attachments":"not an array","extra":23}),
            json!({"attachments":[{"id":"unreadable"}]}),
        ] {
            let original = json!({
                "a":{"text":"한글 🌏","attachments":[{"id":"one","name":"메모.txt","sizeBytes":21}]},
                "b":bad,
                "c":{"text":"","attachments":[{"id":"two"}]}
            });
            let mut saved = original.clone();
            for _ in 0..2 {
                let known = restore(&saved);
                assert_eq!(known.len(), 2);
                assert_eq!(known["a"].text, "한글 🌏");
                assert_eq!(known["a"].attachments[0]["name"], "메모.txt");
                assert!(!known.contains_key("b"));
                assert_eq!(known["c"].attachments[0]["id"], "two");
                let mut next = json!(known);
                preserve_unreadable(&saved, &mut next);
                assert_eq!(next, original);
                saved = next;
            }
        }
    }

    #[test]
    fn a_new_draft_can_replace_an_unreadable_entry_and_clearing_sticks() {
        let old = json!({"a":{"text":"cleared","attachments":[]},"b":{"text":false}});
        let mut next = json!({"b":{"text":"새 초안","attachments":[]}});
        preserve_unreadable(&old, &mut next);
        assert!(next.get("a").is_none());
        assert_eq!(restore(&next)["b"].text, "새 초안");
        let mut empty = json!({});
        preserve_unreadable(&next, &mut empty);
        assert_eq!(empty, json!({}));
        assert!(restore(&empty).is_empty());
    }
}
