//! Text-only prompt recall, shared by the native and web owner composers.
//! The projection is authoritative; keep only an ephemeral navigation position.
use serde_json::Value;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Backward,
    Forward,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Step {
    Replace(String),
    Earlier,
    Ignore,
}

#[derive(Default)]
pub struct History {
    active: Option<Position>,
}

struct Position {
    thread: String,
    message: String,
    text: String,
}

const ATTACHMENT_ONLY: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

// The plain text composers cannot rehydrate a context chip. Remove the entire
// reference (including its label) and one adjoining space, never its payload.
// Fail closed on legacy inline context or a malformed/unresolvable link.
fn plain_text(text: &str) -> Option<Cow<'_, str>> {
    let text = text.trim();
    let text = text.strip_prefix("Ultrathink:\n").unwrap_or(text);
    let mut prompt = Cow::Borrowed(text);
    const END: &str = "](t3-context://v1/";
    if text.contains(END) {
        let mut out = String::new();
        let mut tail = text;
        while let Some((head, link)) = tail.split_once(END) {
            let (before, label) = head.rsplit_once('[')?;
            let (reference, rest) = link.split_once(')')?;
            let (kind, id) = reference.split_once('/')?;
            if label.contains([']', '\n'])
                || label.encode_utf16().count() > 512
                || !(1..=40).contains(&kind.len())
                || !kind.starts_with(|ch: char| ch.is_ascii_lowercase())
                || !kind
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
                || !(1..=128).contains(&id.len())
                || !id
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
            {
                return None;
            }
            out.push_str(before.strip_suffix('!').unwrap_or(before));
            if let Some(rest) = rest.strip_prefix(' ') {
                tail = rest;
            } else {
                if out.ends_with(' ') {
                    out.pop();
                }
                tail = rest;
            }
        }
        out.push_str(tail);
        prompt = Cow::Owned(out.trim().to_owned());
    }
    let trimmed = prompt.trim();
    if trimmed.is_empty()
        || trimmed == ATTACHMENT_ONLY
        || trimmed.starts_with("PLEASE IMPLEMENT THIS PLAN:\n")
        || trimmed.starts_with("[Triggered by schedule task:")
        || [
            "t3-context:",
            "<terminal_context",
            "<element_context",
            "<preview_annotation",
            "<review_comment",
        ]
        .iter()
        .any(|marker| trimmed.contains(marker))
    {
        return None;
    }
    if trimmed.len() != prompt.len() {
        return Some(Cow::Owned(trimmed.to_owned()));
    }
    Some(prompt)
}

fn entry<'a>(thread: &str, row: &'a Value) -> Option<(&'a str, Cow<'a, str>)> {
    let item = &row["item"];
    let id = item["messageId"].as_str()?;
    let direct_source = match item["creationSource"].as_str() {
        Some("web" | "desktop" | "cli") => true,
        // Rust keeps queued_turn on held or removed rows; begin() changes it
        // to turn_start on release. Never recall queued or automated mobile rows.
        Some("mobile") => {
            matches!(
                item["inputIntent"].as_str(),
                Some("turn_start" | "steer" | "promoted_queued_to_steer")
            ) && item["watchEvent"] != true
                && [
                    "idleCompaction",
                    "workflowScript",
                    "workflowStep",
                    "notification",
                    "delegatedCompletion",
                ]
                .into_iter()
                .all(|key| item[key].is_null())
        }
        _ => false,
    };
    if row["visibility"] != "local"
        || row["sourceThreadId"] != thread
        || item["threadId"] != thread
        || item["type"] != "user_message"
        || item["createdBy"] != "user"
        || !direct_source
        || !item["scheduledTaskId"].is_null()
        || !item["context"]["guest"].is_null()
        || !item["linkedSender"].is_null()
        || !item["senderThreadId"].is_null()
        || !(item["inlineContextLength"].is_null() || item["inlineContextLength"] == 0)
        || id.is_empty()
        || id.starts_with("scheduled-task-message:")
    {
        return None;
    }
    Some((id, plain_text(item["text"].as_str()?)?))
}

impl History {
    pub fn reset(&mut self) {
        self.active = None;
    }

    pub fn eligible(&self, thread: &str, current: &str) -> bool {
        !thread.is_empty()
            && (current.is_empty()
                || self
                    .active
                    .as_ref()
                    .is_some_and(|p| p.thread == thread && p.text == current))
    }

    pub fn step<'a>(
        &mut self,
        direction: Direction,
        thread: &str,
        current: &str,
        rows: impl IntoIterator<Item = &'a Value>,
    ) -> Step {
        if !self.eligible(thread, current)
            || (current.is_empty() && direction == Direction::Forward)
        {
            return Step::Ignore;
        }
        let active = self.active.as_ref().filter(|_| !current.is_empty());
        let mut entries = Vec::new();
        for (id, text) in rows.into_iter().filter_map(|row| entry(thread, row)) {
            // Consecutive duplicates keep the newest id, not a global dedup.
            if entries.last().is_some_and(|(_, prev)| *prev == text) {
                entries.pop();
            }
            entries.push((id, text));
        }
        let index = match active {
            None => entries.len(),
            Some(p) => {
                let found = entries
                    .iter()
                    .position(|(id, _)| *id == p.message)
                    .or_else(|| entries.iter().rposition(|(_, text)| *text == p.text));
                let Some(i) = found else { return Step::Ignore };
                i
            }
        };
        let next = match direction {
            Direction::Backward if index == 0 => return Step::Earlier,
            Direction::Backward => index - 1,
            Direction::Forward if index + 1 == entries.len() => {
                self.reset();
                return Step::Replace(String::new());
            }
            Direction::Forward => index + 1,
        };
        let (id, text) = entries.swap_remove(next);
        let text = text.into_owned();
        self.active = Some(Position {
            thread: thread.to_owned(),
            message: id.to_owned(),
            text: text.clone(),
        });
        Step::Replace(text)
    }
}

#[cfg(test)]
mod tests {
    use super::{Direction::*, Step::*, *};
    use serde_json::json;

    fn row(id: &str, text: &str) -> Value {
        json!({"sourceThreadId":"a","visibility":"local","item":{
            "threadId":"a","type":"user_message","createdBy":"user",
            "messageId":id,"text":text,"creationSource":"web"
        }})
    }

    #[test]
    fn remove_chips_without_loading_context_or_attachment_data() {
        let sent = "Look at [Terminal](t3-context://v1/terminal/term-1) please\n    indented  code\n![image](t3-context://v1/image/img-1)";
        assert_eq!(
            plain_text(sent).as_deref(),
            Some("Look at please\n    indented  code")
        );
        let mut message = row(
            "m",
            "Ultrathink:\nCheck [old](t3-context://v1/thread/thread_X) on [remote](t3-context://v1/environment/env_X)",
        );
        message["item"]["context"] =
            json!({"records":[{"contextId":"thread_X","title":"private"}]});
        assert_eq!(entry("a", &message).unwrap().1, "Check on");
        for text in [
            "![image](t3-context://v1/image/img-1)",
            "   ",
            ATTACHMENT_ONLY,
            "PLEASE IMPLEMENT THIS PLAN:\nfoo",
            "Look at [x](t3-context://v3/thread/X)",
            "Malformed t3-context://v1/user/record",
            "raw\n<terminal_context>\nsecret\n</terminal_context>",
            "text\n<review_comment>secret</review_comment>",
        ] {
            assert_eq!(plain_text(text), None, "{text}");
        }
    }

    #[test]
    fn require_a_local_direct_user_in_this_thread() {
        for (field, value) in [
            ("type", json!("assistant_message")),
            ("threadId", json!("other")),
            ("createdBy", json!("agent")),
            ("createdBy", json!("system")),
            ("creationSource", json!("mcp")),
            ("creationSource", json!("server")),
            ("createdBy", Value::Null),
            ("scheduledTaskId", json!("task")),
            (
                "messageId",
                json!("scheduled-task-message:task:1:scheduled"),
            ),
            (
                "text",
                json!("[Triggered by schedule task: Daily]\n\nlegacy scheduled"),
            ),
            ("context", json!({"guest":{"text":"Guest"}})),
            ("inlineContextLength", json!(14)),
        ] {
            let mut message = row("m", "auto");
            message["item"][field] = value;
            assert!(entry("a", &message).is_none(), "{field}");
        }
        let mut foreign = row("m", "fork");
        foreign["sourceThreadId"] = json!("b");
        assert!(entry("a", &foreign).is_none());
        foreign["sourceThreadId"] = json!("a");
        foreign["visibility"] = json!("inherited");
        assert!(entry("a", &foreign).is_none());
    }

    fn mobile(id: &str, text: &str, intent: &str) -> Value {
        let mut message = row(id, text);
        message["item"]["creationSource"] = json!("mobile");
        message["item"]["inputIntent"] = json!(intent);
        message
    }

    #[test]
    fn direct_mobile_prompts_join_local_recall_without_overwriting_edits() {
        // ChatView → session-logic → composerPromptHistory (v0.1.15).
        let rows = [
            row("old", "노트북에서 보낸 글"),
            row("web", "표를 정리해 줘"),
            mobile("phone", "표를 정리해 줘", "turn_start"),
            mobile("follow", "한글로", "steer"),
            mobile("held", "대기 중", "queued_turn"),
        ];
        let mut h = History::default();
        assert_eq!(h.step(Backward, "a", "내 초안", &rows), Ignore);
        assert_eq!(h.step(Backward, "a", "", &rows), Replace("한글로".into()));
        assert_eq!(h.step(Backward, "a", "한글로 수정", &rows), Ignore);
        assert_eq!(
            h.step(Backward, "a", "한글로", &rows),
            Replace("표를 정리해 줘".into())
        );
        assert_eq!(h.active.as_ref().unwrap().message, "phone");
        assert_eq!(
            h.step(Backward, "a", "표를 정리해 줘", &rows),
            Replace("노트북에서 보낸 글".into())
        );
        assert_eq!(
            h.step(Forward, "a", "노트북에서 보낸 글", &rows),
            Replace("표를 정리해 줘".into())
        );
        assert_eq!(
            h.step(Forward, "a", "표를 정리해 줘", &rows),
            Replace("한글로".into())
        );
        assert_eq!(
            h.step(Forward, "a", "한글로", &rows),
            Replace(String::new())
        );
    }

    #[test]
    fn mobile_origin_alone_is_not_evidence_of_direct_authorship() {
        let sent = mobile("phone", "질문", "promoted_queued_to_steer");
        assert_eq!(entry("a", &sent).unwrap().1, "질문");
        for (pointer, value) in [
            ("visibility", json!("inherited")),
            ("sourceThreadId", json!("other")),
            ("item/threadId", json!("other")),
            ("item/type", json!("assistant_message")),
            ("item/createdBy", json!("agent")),
            ("item/createdBy", json!("system")),
            ("item/createdBy", Value::Null),
            ("item/context", json!({"guest":{"text":"guest"}})),
            ("item/scheduledTaskId", json!("job")),
            (
                "item/messageId",
                json!("scheduled-task-message:job:1:scheduled"),
            ),
            ("item/senderThreadId", json!("sender")),
            ("item/linkedSender", json!({})),
            ("item/inlineContextLength", json!(3)),
            ("item/inputIntent", json!("queued_turn")),
            ("item/inputIntent", json!("unknown")),
            ("item/inputIntent", Value::Null),
            ("item/idleCompaction", json!("onReturn")),
            ("item/workflowScript", json!({})),
            ("item/workflowStep", json!("step")),
            ("item/notification", json!({})),
            ("item/delegatedCompletion", json!({})),
            ("item/watchEvent", json!(true)),
        ] {
            let mut r = sent.clone();
            if let Some(key) = pointer.strip_prefix("item/") {
                r["item"][key] = value;
            } else {
                r[pointer] = value;
            }
            assert!(entry("a", &r).is_none(), "{pointer}");
        }
    }

    #[test]
    fn walk_newest_first_then_forward_past_newest_clears_the_draft() {
        let rows = [row("1", "first"), row("2", "second"), row("3", "third")];
        let mut history = History::default();
        let mut step = |direction, current| history.step(direction, "a", current, &rows);
        assert_eq!(step(Forward, ""), Ignore);
        assert_eq!(step(Backward, ""), Replace("third".into()));
        assert_eq!(step(Backward, "third"), Replace("second".into()));
        assert_eq!(step(Forward, "second"), Replace("third".into()));
        assert_eq!(step(Forward, "third"), Replace(String::new()));
        assert_eq!(step(Forward, ""), Ignore);
    }

    #[test]
    fn collapse_only_adjacent_duplicates_and_keep_the_newest_identity() {
        let rows = [
            row("1", "same"),
            row("2", "middle"),
            row("3", "same"),
            row("4", " "),
            row("5", " same "),
        ];
        let mut h = History::default();
        assert_eq!(h.step(Backward, "a", "", &rows), Replace("same".into()));
        assert_eq!(h.active.as_ref().unwrap().message, "5");
        assert_eq!(
            h.step(Backward, "a", "same", &rows[..3]),
            Replace("middle".into())
        );
        assert_eq!(
            h.step(Backward, "a", "middle", &rows),
            Replace("same".into())
        );
        assert_eq!(h.step(Backward, "a", "same", &rows), Earlier);
    }

    #[test]
    fn edited_drafts_and_an_identical_draft_in_another_thread_are_not_positions() {
        let rows = [row("1", "first"), row("2", "second")];
        let mut h = History::default();
        assert_eq!(h.step(Backward, "a", "", &rows), Replace("second".into()));
        for dir in [Backward, Forward] {
            assert_eq!(h.step(dir, "a", "second edited", &rows), Ignore);
            assert_eq!(h.step(dir, "b", "second", &rows), Ignore);
            assert_eq!(h.step(dir, "a", "second", &rows[..1]), Ignore);
        }
        assert_eq!(h.step(Backward, "a", "", &rows), Replace("second".into()));
        h.reset();
        assert_eq!(h.step(Forward, "a", "second", &rows), Ignore);
        assert_eq!(h.step(Backward, "a", "", &[]), Earlier);
    }
}
