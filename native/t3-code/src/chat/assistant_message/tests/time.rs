use super::*;
use crate::locale::{Language, activate};
use chrono::{NaiveDate, NaiveTime};

#[test]
fn reply_times_follow_the_local_calendar_and_the_active_language() {
    let today = NaiveDate::from_ymd_opt(2026, 3, 9).unwrap();
    for (date, en, ko) in [
        ("2026-03-10", "09:25", "09:25"),
        ("2026-03-09", "09:25", "09:25"),
        ("2026-03-08", "yesterday at 09:25", "어제 09:25"),
        ("2026-03-07", "3/7 09:25", "3. 7. 09:25"),
        ("2025-12-31", "12/31/2025 09:25", "2025. 12. 31. 09:25"),
    ] {
        let at = date
            .parse::<NaiveDate>()
            .unwrap()
            .and_time(NaiveTime::from_hms_opt(9, 25, 10).unwrap());
        for (language, expected) in [(Language::English, en), (Language::Korean, ko)] {
            activate(language);
            assert_eq!(clock::compact(at, today), expected);
        }
    }
}

#[test]
fn only_a_finished_owned_reply_uses_spare_space_without_shifting_controls() {
    activate(Language::English);
    let at = chrono::DateTime::parse_from_rfc3339("2021-05-19T23:45:59-07:00").unwrap();
    let label = clock::compact(
        at.with_timezone(&chrono::Local).naive_local(),
        chrono::Local::now().date_naive(),
    );
    let mut reply = item();
    reply["updatedAt"] = json!(at.to_rfc3339());
    let id = egui::Id::new("owned");
    let render = |msg: &Value, width, ticket| {
        draw(&Context::default(), msg, width, ticket, Some(true), vec![])
    };
    for width in [156., 736.] {
        let prior = render(&item(), width, Some(id));
        let shown = render(&reply, width, Some(id));
        assert_eq!(shown.row, prior.row);
        assert_eq!(shown.copy, prior.copy);
        for text in [ANSWER, "⋯", "Codex"] {
            assert_eq!(shown.find(text), prior.find(text));
        }
        assert_eq!(shown.text.iter().any(|(s, _)| s == &label), width > 700.);
        assert!(shown.copied.is_empty());
        assert_eq!(shown.actions, Actions::default());
    }
    for (k, value, ticket) in [
        ("updatedAt", json!("unknown"), Some(id)),
        ("streaming", json!(true), Some(id)),
        ("delivery", json!("async"), Some(id)),
        ("streaming", json!(false), None),
    ] {
        let mut other = reply.clone();
        other[k] = value;
        let shown = render(&other, 736., ticket);
        assert!(
            !shown
                .text
                .iter()
                .any(|(s, _)| s == &label || s == "unknown")
        );
    }
}
