use super::*;

fn branch() -> Draft {
    Draft {
        text: "  /fork\n".into(),
        attachments: vec![json!({"id":"f-1","name":"메모.txt"})],
    }
}

#[test]
fn rejected_fork_has_no_command_or_pending_cleanup_and_retry_is_explicit() {
    let mut state = Related::default();
    let draft = branch();
    let mut recorded = Vec::new();
    let mut attempt = |state: &mut Related, dirty| {
        state
            .begin_fork("a", false, None, None, Some(&draft), dirty)
            .map(|cmd| recorded.push(cmd))
    };
    assert!(attempt(&mut state, true).is_err());
    assert!(state.confirmed(&draft).is_none());
    attempt(&mut state, false).unwrap();
    state.cancel_pending(); // asynchronous refusal from App::receive
    assert!(state.confirmed(&draft).is_none());
    attempt(&mut state, false).unwrap();
    let confirmation = state.confirmed(&draft).unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|c| c["type"] == "thread.fork"
        && c["sourceThreadId"] == "a"
        && c["sideChat"] == false
        && c.get("attachments").is_none()
        && c.get("text").is_none()));
    assert_eq!(recorded[1]["targetThreadId"], confirmation.target);
    assert!(confirmation.slash == Some(branch()));
    assert!(state.confirmed(&draft).is_none());
}

#[test]
fn late_branch_success_does_not_follow_after_edits_or_switch() {
    for step in 0..3 {
        let mut state = Related::default();
        let mut draft = branch();
        state
            .begin_fork("a", false, None, None, Some(&draft), false)
            .unwrap();
        match step {
            0 => draft.text = "이어서 쓸 내용".into(),
            1 => draft.attachments.push(json!({"id":"added"})),
            _ => state = Related::default(), // App::switch resets Related, even on A→B→A
        }
        assert!(state.confirmed(&draft).is_none());
        assert!(state.confirmed(&branch()).is_none());
    }
}

#[test]
fn direct_menu_fork_does_not_treat_matching_editor_text_as_a_command() {
    let mut state = Related::default();
    let command = state
        .begin_fork("a", false, Some("run".into()), None, None, false)
        .unwrap();
    assert_eq!(command["sourcePoint"], json!({"type":"run","runId":"run"}));
    assert!(state.confirmed(&branch()).unwrap().slash.is_none());
    let side = state
        .begin_fork("a", true, None, Some("인용".into()), None, true)
        .unwrap();
    assert_eq!(side["sideChat"], true);
    let pending = state.confirmed(&branch()).unwrap();
    assert_eq!(pending.quote.as_deref(), Some("인용"));
    assert!(pending.slash.is_none());
}

#[test]
fn side_and_btw_use_whole_case_insensitive_tokens_only() {
    for (input, expected) in [
        (" /SIDE  why?\nline two ", "why?\nline two"),
        ("/BtW  @한글/파일", "@한글/파일"),
        ("\u{feff}/sIde\u{a0}🙂", "🙂"),
        (" /bTw  \n", ""),
        ("/SIDE", ""),
    ] {
        assert_eq!(side_prompt(input), Some(expected));
    }
    for input in [
        "why /side",
        "/fork",
        "/btw-maybe",
        "//side",
        "/sides",
        "/SIDE/path",
        "/btw\u{85}note",
    ] {
        assert_eq!(side_prompt(input), None);
    }
}

#[test]
fn side_code_preserves_indentation_but_single_lines_and_nested_commands_trim() {
    for (input, expected) in [
        (
            "/side\n    if ready:\n        print('go')\n",
            "    if ready:\n        print('go')",
        ),
        (
            "/btw \n\n  retries: 3\n  timeout: 30",
            "  retries: 3\n  timeout: 30",
        ),
        (
            "/BtW\r\n\tprint(1)\r\n\tprint(2)\r\n",
            "\tprint(1)\r\n\tprint(2)",
        ),
        ("/SIDE\n    한 줄\n", "한 줄"),
        ("/side\n   /model now\n   a", "/model now\n   a"),
        ("/btw\n   /path/file\n   b", "   /path/file\n   b"),
        ("/btw\n   //source\n   c", "   //source\n   c"),
        ("/side\n   /\n   d", "   /\n   d"),
    ] {
        assert_eq!(side_prompt(input), Some(expected));
    }
}

#[test]
fn fork_errors_follow_the_ui_language_without_consuming_text() {
    use crate::locale::{Language, activate};
    let mut state = Related::default();
    let draft = branch();
    for (lang, expected) in [
        (Language::Korean, "분기 전에 편집한 파일을 저장해 주세요."),
        (Language::English, "Save the edited file before forking."),
    ] {
        activate(lang);
        let got = state.begin_fork("a", false, None, None, Some(&draft), true);
        assert_eq!(got.unwrap_err(), expected);
        assert!(state.confirmed(&draft).is_none());
        assert!(draft == branch());
    }
}
