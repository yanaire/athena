use super::*;
use egui::{ImeEvent, Key};

fn choices() -> Value {
    json!({"type":"user_input_request","id":"ask","questions":[{
        "id":"q","question":"Pick","multiSelect":true,"required":true,
        "minSelections":2,"allowCustomAnswer":true,
        "options":[{"label":"A","value":"a"},{"label":"B","value":" b "}]
    }]})
}

fn submitted(values: Value) -> Value {
    json!({"type":"runtime-request.respond","requestId":"ask","answers":{"q":values}})
}

#[test]
fn only_live_checked_choices_count_even_with_custom_text() {
    for (language, hint, submit, end) in [
        (
            Language::English,
            "Type your answer",
            "Submit answer",
            "Select at least 2 · 2 selected",
        ),
        (
            Language::Korean,
            "직접 입력",
            "답변 보내기",
            "최소 2개 선택 · 2개 선택됨",
        ),
    ] {
        activate(language);
        let item = choices();
        let mut c = Card::shown(&item);
        assert!(c.click(&item, hint).is_none());
        assert!(
            c.frame(&item, vec![Event::Text("기타 😃".into())])
                .is_none()
        );
        assert!(c.click(&item, submit).is_none());
        assert!(c.click(&item, "A").is_none());
        assert!(c.click(&item, submit).is_none());
        assert!(c.click(&item, "B").is_none());
        assert!(c.labels.contains_key(end));
        assert_eq!(
            c.click(&item, submit),
            Some(submitted(json!(["a", " b ", "기타 😃"])))
        );
        assert!(c.frame(&item, vec![]).is_none());
    }
    activate(Language::English);
}

#[test]
fn aliases_are_one_check_and_stale_or_duplicate_values_never_qualify() {
    activate(Language::English);
    let mut item = choices();
    item["questions"][0]["options"] = json!([
        {"label":"A","value":"a"},{"label":"Alias","value":"a"},{"label":"B"}
    ]);
    let mut c = Card::shown(&item);
    assert!(c.click(&item, "A").is_none());
    assert!(c.labels.contains_key("Select at least 2 · 1 selected"));
    assert!(c.click(&item, "Submit answer").is_none());
    assert!(c.click(&item, "Alias").is_none());
    assert!(c.labels.contains_key("Select at least 2 · 0 selected"));
    assert!(c.click(&item, "B").is_none());
    assert!(c.click(&item, "Alias").is_none());
    for invalid in ["a", "stale"] {
        c.answers
            .selected
            .get_mut("q")
            .unwrap()
            .push(invalid.into());
        assert!(c.frame(&item, vec![]).is_none());
        assert!(c.click(&item, "Submit answer").is_none());
        c.answers.selected.get_mut("q").unwrap().pop();
    }
    // The direct fixture repair above bypassed the UI. Draw the enabled
    // form before clicking: egui hit-tests the preceding frame.
    assert_eq!(c.answers.selected["q"], ["B", "a"]);
    assert!(c.frame(&item, vec![]).is_none());
    assert!(c.labels.contains_key("Select at least 2 · 2 selected"));
    assert_eq!(
        c.click(&item, "Submit answer"),
        Some(submitted(json!(["B", "a"])))
    );
    assert!(c.frame(&item, vec![]).is_none());
}

#[test]
fn replacing_options_retires_presses_and_checks_not_custom_text() {
    activate(Language::English);
    let item = choices();
    for change in 0..4 {
        let mut other = item.clone();
        let opts = &mut other["questions"][0]["options"];
        match change {
            0 => opts[0]["value"] = json!("another"),
            1 => opts[0]["label"] = json!("X"),
            2 => opts.as_array_mut().unwrap().swap(0, 1),
            _ => {
                opts.as_array_mut().unwrap().remove(0);
            }
        }
        for back in [false, true] {
            for label in ["B", "Submit answer"] {
                let mut c = Card::shown(&item);
                assert!(c.click(&item, "A").is_none());
                assert!(c.click(&item, "B").is_none());
                c.answers.typed.insert("q".into(), "직접".into());
                let pos = c.labels[label];
                assert!(c.frame(&item, gesture(pos, true)).is_none());
                let now = if back {
                    assert!(c.frame(&other, vec![]).is_none());
                    &item
                } else {
                    &other
                };
                assert!(c.frame(now, gesture(pos, false)).is_none());
                assert!(c.answers.selected["q"].is_empty());
                assert_eq!(c.answers.typed["q"], "직접");
                assert!(c.click(now, "Submit answer").is_none());
            }
        }
    }
}

#[test]
fn unaffected_choices_and_the_existing_stop_remain_independent() {
    activate(Language::English);
    let mut item = choices();
    item["questions"].as_array_mut().unwrap().push(json!({
        "id":"extra","multiSelect":true,"required":false,
        "question":"Extra","options":[{"label":"C","value":"c"}]
    }));
    let mut c = Card::shown(&item);
    assert!(c.click(&item, "C").is_none());
    assert!(c.click(&item, "A").is_none());
    let stop = c.labels["Stop"];
    assert!(c.frame(&item, gesture(stop, true)).is_none());
    item["questions"][0]["options"][0]["value"] = json!("different");
    assert_eq!(
        c.frame(&item, gesture(stop, false)),
        Some(json!({"type":"thread.stop"}))
    );
    assert_eq!(c.answers.selected["extra"], ["c"]);
    assert!(c.answers.selected["q"].is_empty());
}

#[test]
fn unrelated_forms_keep_their_original_behavior() {
    activate(Language::English);
    for mut q in [
        json!({"multiSelect":false,"required":true,"minSelections":1}),
        json!({"multiSelect":true,"required":false,"minSelections":1}),
        json!({"multiSelect":true,"minSelections":1}),
        json!({"multiSelect":true,"required":true}),
        json!({"multiSelect":true,"required":true,"minSelections":0}),
    ] {
        q["question"] = json!("Other");
        q["id"] = json!("q");
        q["initialAnswer"] = json!("initial");
        let multi = q["multiSelect"] == true;
        let mut item = choices();
        item["questions"][0] = q;
        let mut c = Card::shown(&item);
        assert!(!c.labels.keys().any(|s| s.starts_with("Select at least")));
        let values = if multi {
            json!(["initial"])
        } else {
            json!("initial")
        };
        assert_eq!(c.click(&item, "Submit answer"), Some(submitted(values)));
    }
}

#[test]
fn keyboard_checks_and_submit_require_a_fresh_gesture() {
    activate(Language::English);
    let mut item = choices();
    item["questions"][0]["allowCustomAnswer"] = json!(false);
    // Two identically labelled choices still have distinct explicit wire values.
    item["questions"][0]["options"][1]["label"] = json!("A");
    let mut c = approval_focus(&item, 2);
    assert!(c.frame(&item, keystroke(Key::Space, false)).is_none());
    assert_eq!(c.answers.selected["q"], ["a"]);
    for step in 0..2 {
        assert!(c.frame(&item, keystroke(Key::Tab, false)).is_none());
        assert!(c.frame(&item, vec![]).is_none());
        let mut mixed = keystroke(Key::Enter, false);
        mixed.push(Event::Ime(ImeEvent::Commit("한".into())));
        assert!(c.frame(&item, mixed).is_none());
        if step == 0 {
            assert_eq!(c.answers.selected["q"], ["a"]);
            assert!(c.frame(&item, keystroke(Key::Space, false)).is_none());
            assert_eq!(c.answers.selected["q"], ["a", " b "]);
        }
    }
    assert_eq!(
        c.frame(&item, keystroke(Key::Enter, false)),
        Some(submitted(json!(["a", " b "])))
    );
}

#[test]
fn equivalent_refresh_preserves_checks_and_same_id_reorder_preserves_typing_focus() {
    activate(Language::English);
    let mut item = choices();
    let mut c = Card::shown(&item);
    assert!(c.click(&item, "A").is_none());
    assert!(c.click(&item, "Type your answer").is_none());
    let original = c.ctx.memory(|m| m.focused()).expect("focused answer");
    assert!(
        c.frame(&item.clone(), vec![Event::Text("공".into())])
            .is_none()
    );
    assert_eq!(c.answers.selected["q"], ["a"]);
    item["questions"][0]["options"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    assert!(c.frame(&item, vec![Event::Text("백".into())]).is_none());
    assert_eq!(c.ctx.memory(|m| m.focused()), Some(original));
    assert_eq!(c.answers.typed["q"], "공백");
    assert!(c.answers.selected["q"].is_empty());
    assert!(c.click(&item, "Submit answer").is_none());
}

#[test]
fn positive_integer_required_multiselect_only() {
    use super::super::minimum::limit;
    let item = choices();
    let base = &item["questions"][0];
    assert_eq!(limit(base), Some(2));
    for key in ["required", "multiSelect", "minSelections"] {
        let mut q = base.clone();
        for malformed in [
            json!(0),
            json!(1.5),
            json!(-1),
            json!(false),
            json!(null),
            json!("2"),
        ] {
            q[key] = malformed;
            assert_eq!(limit(&q), None);
        }
        q.as_object_mut().unwrap().remove(key);
        assert_eq!(limit(&q), None);
    }
}
