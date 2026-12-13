use super::*;
use crate::locale::{Language, activate};

fn window(period: Period, now: &str) -> Window {
    Window::new(period, now.parse::<chrono::DateTime<Utc>>().unwrap())
}
fn sample(day: &str, model: &str) -> Value {
    json!({"day":day,"provider":"demo","model":model,"costUsd":0.125,
        "unpricedRecords":0,"records":1,"totals":{"uncachedInputTokens":16,"cachedInputTokens":2,
        "cacheCreationTokens":3,"outputTokens":11,"reasoningTokens":8}})
}
fn report(window: &Window, buckets: Vec<Value>) -> Value {
    let mut v = window.input();
    v["contractVersion"] = json!(6);
    v["buckets"] = json!(buckets);
    v
}
#[test]
fn last_day_is_a_rolling_interval_not_today_or_two_full_days() {
    let p = window(Period::PastDay, "2028-03-01T00:15:59.999Z");
    assert_eq!(
        p.input(),
        json!({"sinceDay":"2028-02-29","untilDay":"2028-03-01","timeZone":"UTC","resolution":"hour","sinceTime":"2028-02-29T00:15:00.000Z","untilTime":"2028-03-01T00:15:00.000Z"})
    );
    let mut first = sample("2028-02-29", "A");
    first["hourStart"] = json!("2028-02-29T00:00:00+00:00");
    let mut last = sample("2028-03-01", "B");
    last["hourStart"] = json!("2028-03-01T00:00:00+00:00");
    let r = report(&p, vec![last, first]);
    let view = Summary::read(&p, &r, "").unwrap();
    assert_eq!(view.series.len(), 25);
    assert_eq!(view.series[0].1.input, 21);
    assert_eq!(view.series[1].1.input, 0);
    assert_eq!(view.series[24].1.input, 21);
    let aligned = window(Period::PastDay, "2028-03-01T00:00:00Z");
    assert_eq!(aligned.buckets().len(), 24);
    assert!(Summary::read(&aligned, &r, "").is_none());
}
#[test]
fn reports_use_real_calendar_lengths_and_preserve_zero_days() {
    for (period, days, from) in [
        (Period::Week, 7, "2025-12-26"),
        (Period::Month, 30, "2025-12-03"),
        (Period::Quarter, 90, "2025-10-04"),
    ] {
        let w = window(period, "2026-01-01T01:47:43Z");
        let input = w.input();
        assert_eq!(input["sinceDay"], from);
        assert_eq!(input["untilDay"], "2026-01-01");
        assert!(input.get("sinceTime").is_none());
        let mut b = sample("2026-01-01", "한글");
        b["totals"]["outputTokens"] = json!(u64::MAX);
        let r = report(&w, vec![sample(from, "a"), b]);
        let sum = Summary::read(&w, &r, "").unwrap();
        assert_eq!(sum.series.len(), days);
        assert_eq!(sum.series[0].1.number(Metric::Tokens), Some(32.));
        assert_eq!(sum.series[1].1.number(Metric::Cost), Some(0.));
        assert_eq!(sum.total.input, 42);
        assert_eq!(sum.total.output, 11 + u128::from(u64::MAX));
        assert_eq!(sum.total.cost_label(), "$0.2500");
        assert_eq!(Summary::read(&w, &r, "한글").unwrap().total.input, 21);
        assert_eq!(Summary::read(&w, &r, "DEMO").unwrap().models.len(), 2);
        assert!(Summary::read(&w, &r, "absent").unwrap().models.is_empty());
    }
}
#[test]
fn missing_price_is_not_zero_and_reasoning_is_not_charged_twice() {
    let p = window(Period::Week, "2025-03-17T12:50:00Z");
    let mut row = sample("2025-03-12", "A");
    row["costUsd"] = json!(0.0);
    row["unpricedRecords"] = json!(1);
    let mut other = sample("2025-03-13", "A");
    other["provider"] = json!("other");
    let r = report(&p, vec![row, other]);
    let view = Summary::read(&p, &r, "").unwrap();
    assert_eq!(view.models.len(), 2);
    assert_eq!(view.total.number(Metric::Tokens), Some(64.0));
    assert_eq!(view.total.number(Metric::Cost), Some(0.125));
    assert_eq!(view.series[1].1.number(Metric::Cost), None);
    assert_eq!(view.series[1].1.number(Metric::Tokens), Some(32.));
    activate(Language::English);
    assert_eq!(view.series[1].1.cost_label(), "Unpriced");
    assert!(view.total.label(Metric::Cost).contains("partial"));
    activate(Language::Korean);
    assert_eq!(view.series[1].1.cost_label(), "가격 미확인");
    assert!(view.total.label(Metric::Cost).contains("일부"));
    activate(Language::English);
}
#[test]
fn unverified_data_never_migrates_to_a_new_period_or_profile() {
    let day = "2025-08-09";
    let w = window(Period::Week, "2025-08-09T12:00:00Z");
    let valid = report(&w, vec![sample(day, "X")]);
    for (field, val) in [
        ("timeZone", json!("Asia/Seoul")),
        ("contractVersion", json!(5)),
        ("sinceDay", json!(day)),
        ("notModified", json!(true)),
        ("buckets", Value::Null),
    ] {
        let mut v = valid.clone();
        v[field] = val;
        assert!(Summary::read(&w, &v, "").is_none());
    }
    for (field, val) in [
        ("hourStart", json!(day)),
        ("day", json!("2025-08-10")),
        ("records", json!(0)),
        ("unpricedRecords", json!(2)),
        ("costUsd", Value::Null),
    ] {
        let mut v = valid.clone();
        v["buckets"][0][field] = val;
        assert!(Summary::read(&w, &v, "").is_none());
    }
    let owner = |generation, access, environment: &str| Owner {
        generation,
        access,
        environment: environment.to_owned(),
    };
    let mut read = Read {
        serial: 7,
        window: w,
        owner: owner(2, 9, "me"),
        snapshot: None,
        visible: Default::default(),
    };
    for (serial, test) in [
        (6, owner(2, 9, "me")),
        (7, owner(3, 9, "me")),
        (7, owner(2, 10, "me")),
        (7, owner(2, 9, "them")),
    ] {
        read.accept(serial, &test, valid.clone());
        assert!(read.snapshot.is_none());
    }
    read.accept(7, &owner(2, 9, "me"), valid.clone());
    read.accept(7, &owner(2, 9, "me"), report(&read.window, vec![]));
    assert_eq!(read.snapshot, Some(valid));
    assert!(std::ptr::eq(
        read.summary("").unwrap(),
        read.summary("").unwrap()
    ));
    read.visible.take();
    assert!(read.summary("different").unwrap().models.is_empty());
}
