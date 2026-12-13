use super::*;
use crate::locale::{Language, activate, tr};

const START: &str = "2019-06-21T23:30:40-07:00";
const UPDATE: &str = "2021-12-07T14:28:00+09:00";

fn expected(stamp: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(stamp)
        .unwrap()
        .with_timezone(&chrono::Local)
        .format(tr("%-m/%-d/%Y %H:%M", "%Y. %-m. %-d. %H:%M"))
        .to_string()
}

fn visible(item: &Value, width: f32) -> Row {
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [61, 91, 203]);
    let show = |events| draw(&ctx, width, item, true, 1, events);
    let idle = show(vec![]);
    assert!(idle.footer.is_empty());
    let row = show(vec![Event::PointerMoved(idle.body.center())]);
    assert_eq!(
        (row.body, row.bubble, row.copy),
        (idle.body, idle.bubble, idle.copy)
    );
    assert!(!row.clicked && row.copied.is_empty());
    row
}

#[test]
fn sent_time_prefers_the_original_instant_and_only_falls_back_for_absence() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        let mut item = prompt(PROMPT);
        item["updatedAt"] = json!(UPDATE);
        for start in [None, Some(Value::Null), Some(json!(START))] {
            if let Some(start) = start {
                item["startedAt"] = start;
            }
            let stamp = if item["startedAt"].is_null() {
                UPDATE
            } else {
                START
            };
            let row = visible(&item, 736.);
            let (_, rect) = row
                .footer
                .iter()
                .find(|(label, _)| *label == expected(stamp))
                .unwrap();
            assert!(rect.left() >= 0. && rect.right() < row.edit.unwrap().left());
            assert!(row.edit.unwrap().right() < row.copy.unwrap().left());
            assert!(!row.footer.iter().any(|(s, _)| s == tr("You", "나")));
        }
        let narrow = visible(&item, 152.);
        assert!(narrow.footer.iter().any(|(s, _)| s == tr("You", "나")));
        assert_eq!(narrow.edit, visible(&prompt(PROMPT), 152.).edit);
    }
}

#[test]
fn no_timestamp_for_unverified_prompts_or_invalid_start() {
    activate(Language::English);
    for (field, value) in [
        ("startedAt", json!("")),
        ("startedAt", json!("invalid")),
        ("startedAt", json!(false)),
        ("threadId", json!("other")),
        ("environmentId", json!("foreign")),
        ("messageId", Value::Null),
        ("context", json!({"guest":{}})),
        ("createdBy", json!("agent")),
        ("inputIntent", json!("queued_turn")),
        ("creationSource", json!("mcp")),
        ("streaming", json!(true)),
        ("delivery", json!("async")),
    ] {
        let mut item = prompt(PROMPT);
        item["startedAt"] = json!(START);
        item["updatedAt"] = json!(UPDATE);
        item[field] = value;
        let row = visible(&item, 736.);
        assert!(row.footer.iter().any(|(s, _)| s == "You"), "{field}");
        assert!(!row.footer.iter().any(|(s, _)| s.contains(':')), "{field}");
    }
}
