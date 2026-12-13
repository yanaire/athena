//! Synthetic RawInput only. The host has no network or keyboard service.
use super::*;
use egui::ImeEvent;

fn edit(h: &mut Host, ticket: &Ticket, key: &ThreadKey, events: Vec<Event>) -> FullOutput {
    let output = read(h, ticket, key, RawInput { events, ..raw() });
    assert_eq!(output.action, Ok(None));
    assert!(output.frame.platform_output.commands.is_empty());
    output.frame
}

fn enable(h: &mut Host, current: &Ticket, key: &ThreadKey) -> Ticket {
    assert!(h.set_local_draft(current, true));
    let active = h.ticket();
    for _ in 0..3 {
        edit(h, &active, key, vec![]);
    }
    assert!(h.local_draft(&active).is_some());
    active
}

fn focus(h: &mut Host, ticket: &Ticket, key: &ThreadKey) {
    let initial = edit(h, ticket, key, vec![]);
    let target = find(&initial, "Ask anything").center();
    for down in [true, false] {
        edit(h, ticket, key, pointer(target, down).events);
    }
    assert!(edit(h, ticket, key, vec![]).platform_output.ime.is_some());
}

fn typing() -> (Host, Ticket, ThreadKey) {
    let mut h = host();
    let token = thread(&mut h);
    let k = key("Notebook");
    let t = enable(&mut h, &token, &k);
    focus(&mut h, &t, &k);
    (h, t, k)
}

fn mark(text: &str) -> Event {
    Event::Ime(ImeEvent::Preedit(text.into()))
}
fn commit(text: &str) -> Event {
    Event::Ime(ImeEvent::Commit(text.into()))
}
fn text(text: &str) -> Event {
    Event::Text(text.into())
}

#[test]
fn opt_in_plain_text_enter_and_paste_only_change_the_current_local_draft() {
    let mut h = host();
    let before = h.ticket();
    assert!(!h.set_local_draft(&before, true));
    let token = thread(&mut h);
    let k = key("Notebook");
    let out = edit(&mut h, &token, &k, vec![text("invisible")]);
    assert!(!texts(&out).any(|(s, _)| s == "Ask anything"));
    assert!(h.local_draft(&token).is_none());
    let t = enable(&mut h, &token, &k);
    assert!(!h.set_local_draft(&token, false));
    focus(&mut h, &t, &k);
    edit(&mut h, &t, &k, vec![text("초안")]);
    edit(&mut h, &t, &k, press(Key::Enter).events);
    edit(&mut h, &t, &k, vec![Event::Paste("t3-context:\na".into())]);
    assert_eq!(h.local_draft(&t), Some("초안\nt3-context:\na"));
    assert!(h.set_local_draft(&t, false));
    assert!(h.local_draft(&t).is_none());
    let off = h.ticket();
    let out = edit(&mut h, &off, &k, vec![text("ignored")]);
    assert!(!texts(&out).any(|(s, _)| s.contains("초안")));
    let restored = enable(&mut h, &off, &k);
    assert_eq!(h.local_draft(&restored), Some("초안\nt3-context:\na"));
}

#[test]
fn composition_is_transient_cancel_and_confirm_do_not_corrupt_or_duplicate_committed_text() {
    let (mut h, t, k) = typing();
    edit(
        &mut h,
        &t,
        &k,
        vec![text("안"), Event::Ime(ImeEvent::Enabled), mark("ㄴ")],
    );
    let out = edit(&mut h, &t, &k, vec![mark("녀")]);
    find(&out, "녀");
    assert_eq!(h.local_draft(&t), Some("안"));
    edit(&mut h, &t, &k, press(Key::Backspace).events);
    assert_eq!(h.local_draft(&t), Some("안"));
    let mut events = press(Key::Enter).events;
    events.extend([commit("녕"), Event::Ime(ImeEvent::Disabled)]);
    edit(&mut h, &t, &k, events);
    assert_eq!(h.local_draft(&t), Some("안녕"));
    edit(
        &mut h,
        &t,
        &k,
        vec![mark("요"), Event::Ime(ImeEvent::Disabled), commit("요")],
    );
    edit(&mut h, &t, &k, vec![mark("하")]);
    edit(&mut h, &t, &k, press(Key::Escape).events);
    edit(&mut h, &t, &k, vec![commit("하")]);
    assert_eq!(h.local_draft(&t), Some("안녕"));
    let mut events = vec![mark("ㅎ"), commit("해")];
    events.extend(press(Key::Enter).events);
    edit(&mut h, &t, &k, events);
    edit(&mut h, &t, &k, vec![text("해")]);
    assert_eq!(h.local_draft(&t), Some("안녕해해"));
}

#[test]
fn late_events_cannot_follow_a_reused_thread_id_across_environments_or_return_visits() {
    let (mut h, a, notebook) = typing();
    edit(
        &mut h,
        &a,
        &notebook,
        vec![text("Notebook text"), mark("ㄴ")],
    );
    assert!(h.back(&a));
    let desk = key("Desk");
    let selected = open(&mut h, "Desk");
    let token = observe(
        &mut h,
        &selected,
        &live(&desk, &env("Desk")),
        Reader::Operator,
    );
    let b = enable(&mut h, &token, &desk);
    assert_eq!(h.local_draft(&b), Some(""));
    assert_eq!(h.local_draft(&a), None);
    focus(&mut h, &b, &desk);
    rejected(
        read(
            &mut h,
            &a,
            &notebook,
            RawInput {
                events: vec![text("old"), commit("너")],
                ..raw()
            },
        ),
        Rejected::Stale,
    );
    edit(&mut h, &b, &desk, vec![commit("너")]);
    assert_eq!(h.local_draft(&b), Some(""));
    focus(&mut h, &b, &desk);
    edit(&mut h, &b, &desk, vec![text("Desk text")]);
    assert_eq!(h.local_draft(&b), Some("Desk text"));
    assert!(h.back(&b));
    let returned = thread(&mut h);
    let now = enable(&mut h, &returned, &notebook);
    let out = edit(&mut h, &now, &notebook, vec![commit("너")]);
    assert_eq!(h.local_draft(&now), Some("Notebook text"));
    assert!(!texts(&out).any(|(s, _)| s.contains("Desk") || s == "ㄴ"));
    assert!(h.local_draft(&b).is_none());
    assert!(h.local_draft(&a).is_none());
}

#[test]
fn revocation_deletion_guest_and_source_invalidation_forget_private_text() {
    for mode in ["observer", "guest", "archived", "removed", "source"] {
        let (mut h, t, k) = typing();
        let e = env("Notebook");
        edit(&mut h, &t, &k, vec![text("private"), mark("ㄷ")]);
        let mut row = live(&k, &e);
        let denied = match mode {
            "observer" => observe(&mut h, &t, &row, Reader::Observer),
            "guest" => observe(&mut h, &t, &row, Reader::Guest),
            "archived" => {
                row.selected.as_mut().unwrap().archived_or_deleted = true;
                observe(&mut h, &t, &row, Reader::Operator)
            }
            "removed" => {
                row.removed_by_shell = true;
                observe(&mut h, &t, &row, Reader::Operator)
            }
            _ => {
                h.invalidate();
                h.ticket()
            }
        };
        assert!(!h.set_local_draft(&denied, true), "{mode}");
        assert_eq!(h.local_draft(&t), None);
        let restored = observe(&mut h, &denied, &live(&k, &e), Reader::Operator);
        let now = enable(&mut h, &restored, &k);
        assert_eq!(h.local_draft(&now), Some(""), "{mode}");
    }
}

#[test]
fn focus_loss_and_cached_reconnect_require_fresh_access_and_keep_only_committed_text() {
    let (mut h, t, k) = typing();
    let e = env("Notebook");
    edit(&mut h, &t, &k, vec![text("kept"), mark("ㄷ")]);
    let mut blur = press(Key::Enter);
    blur.events
        .extend([commit("다"), Event::WindowFocused(false)]);
    rejected(read(&mut h, &t, &k, blur), Rejected::Hidden);
    let blank = h.ticket();
    assert!(!h.set_local_draft(&blank, true));
    rejected(read(&mut h, &blank, &k, raw()), Rejected::Hidden);
    let mut row = live(&k, &e);
    row.read.connection = Connection::Reconnecting;
    row.read.detail = Detail::Cached;
    let cached = observe(&mut h, &blank, &row, Reader::Operator);
    assert!(!h.set_local_draft(&cached, true));
    let out = edit(&mut h, &cached, &k, vec![commit("다")]);
    assert!(!texts(&out).any(|(s, _)| s.contains("kept")));
    let restored = observe(&mut h, &cached, &live(&k, &e), Reader::Operator);
    let now = enable(&mut h, &restored, &k);
    assert_eq!(h.local_draft(&now), Some("kept"));
}

#[test]
fn approval_and_prompt_requests_suspend_drafts_without_injecting_pending_events() {
    for pending_input in [false, true] {
        let (mut h, t, k) = typing();
        edit(&mut h, &t, &k, vec![text("held"), mark("ㅁ")]);
        let notice = Notices {
            pending_input,
            pending_approvals: usize::from(!pending_input),
        };
        let snapshot = Snapshot {
            key: &k,
            entries: &[],
            runs: &[],
            notices: Some(Scoped {
                key: &k,
                value: notice,
            }),
            suggestions: &[],
        };
        let out = h.run(
            &t,
            RawInput {
                events: vec![commit("무"), text("unsafe")],
                ..raw()
            },
            Page::Thread {
                title: "Current title",
                subtitle: "Notebook",
                snapshot: &snapshot,
                local: None,
            },
            1.,
        );
        assert_eq!(out.action, Ok(None));
        assert!(!texts(&out.frame).any(|(s, _)| s.contains("held")));
        assert!(h.local_draft(&t).is_none());
        let now = enable(&mut h, &t, &k);
        assert_eq!(h.local_draft(&now), Some("held"));
    }
}

#[test]
fn soft_keyboard_resize_respects_safe_area_and_reflows_a_long_draft_without_submission() {
    let (mut h, t, k) = typing();
    let draft = "one long draft line\n".repeat(50);
    edit(&mut h, &t, &k, vec![Event::Paste(draft.clone())]);
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 350.))),
        safe_area_insets: Some(SafeAreaInsets(MarginF32 {
            top: 20.,
            bottom: 12.,
            left: 6.,
            right: 6.,
        })),
        ..raw()
    };
    let snapshot = Snapshot {
        key: &k,
        entries: &[],
        runs: &[],
        notices: None,
        suggestions: &[],
    };
    for tick in 0..30 {
        let out = h.run(
            &t,
            input.clone(),
            Page::Thread {
                title: "Current title",
                subtitle: "Notebook",
                snapshot: &snapshot,
                local: None,
            },
            1.3,
        );
        assert_eq!(out.action, Ok(None));
        let title = find(&out.frame, "Current title");
        let area = out.frame.shapes.iter().find(|s| {
            matches!(&s.shape, Shape::Text(x) if x.galley.text().contains("one long draft line"))
        }).expect("visible multiline editor").clip_rect;
        assert!(title.top() >= 20. && area.top() > title.bottom());
        assert!(area.left() >= 6. && area.right() <= 314. && area.bottom() <= 338.);
        assert_eq!(h.local_draft(&t), Some(draft.as_str()));
        if tick == 29 {
            let caret = out.frame.platform_output.ime.unwrap().cursor_rect;
            assert!(
                area.contains(caret.center()),
                "caret={caret:?}, visible={area:?}"
            );
        }
    }
}

#[test]
fn a_tap_in_the_lower_half_of_the_empty_dock_focuses_text_input() {
    let mut h = host();
    let token = thread(&mut h);
    let k = key("Notebook");
    let active = enable(&mut h, &token, &k);
    let target = pos2(180., 824.);
    for down in [true, false] {
        edit(&mut h, &active, &k, pointer(target, down).events);
    }
    edit(&mut h, &active, &k, vec![text("visible")]);
    assert_eq!(h.local_draft(&active), Some("visible"));
}

#[test]
fn changing_a_marked_syllable_keeps_the_caret_and_feed_still() {
    let (mut h, t, k) = typing();
    let initial = edit(&mut h, &t, &k, vec![text("오늘")]);
    let initial = initial.platform_output.ime.unwrap().cursor_rect;
    for value in ["ㅇ", "아", "안"] {
        let shown = edit(&mut h, &t, &k, vec![mark(value)]);
        let caret = shown.platform_output.ime.unwrap().cursor_rect;
        let shown_mark = find(&shown, value);
        assert_eq!(caret, initial);
        assert!(
            shown_mark.left() >= caret.left()
                && shown_mark.center().y >= caret.top()
                && shown_mark.center().y <= caret.bottom(),
            "mark={shown_mark:?} caret={caret:?}"
        );
    }
    edit(&mut h, &t, &k, vec![Event::Ime(ImeEvent::Disabled)]);
    edit(&mut h, &t, &k, press(Key::ArrowLeft).events);
    let candidate = edit(&mut h, &t, &k, vec![mark("느")]);
    let text = find(&candidate, "오늘");
    assert!(find(&candidate, "느").bottom() < text.top());
    assert_eq!(h.local_draft(&t), Some("오늘"));
    edit(&mut h, &t, &k, vec![commit("느")]);
    assert_eq!(h.local_draft(&t), Some("오느늘"));
}

#[test]
fn starting_with_a_preedit_suppresses_the_empty_prompt_until_cancelled() {
    let (mut h, t, k) = typing();
    let edit_frame = edit(&mut h, &t, &k, vec![mark("ㅁ")]);
    find(&edit_frame, "ㅁ");
    assert!(!texts(&edit_frame).any(|(s, _)| s == "Ask anything"));
    let cancelled = edit(&mut h, &t, &k, vec![Event::Ime(ImeEvent::Disabled)]);
    find(&cancelled, "Ask anything");
    assert_eq!(h.local_draft(&t), Some(""));
}

#[test]
fn wrong_snapshot_cannot_read_the_field_or_deliver_a_deferred_edit() {
    let (mut h, t, k) = typing();
    edit(&mut h, &t, &k, vec![text("kept"), mark("ㄱ")]);
    rejected(
        read(
            &mut h,
            &t,
            &key("Desk"),
            RawInput {
                events: vec![commit("가"), text("ignored")],
                ..raw()
            },
        ),
        Rejected::Feed(FeedError::WrongThread),
    );
    assert!(h.local_draft(&t).is_none());
    let fresh = enable(&mut h, &t, &k);
    assert_eq!(h.local_draft(&fresh), Some("kept"));
    let mut tiny = raw();
    tiny.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 155.)));
    tiny.events = vec![text("hidden")];
    assert_eq!(read(&mut h, &fresh, &k, tiny).action, Ok(None));
    assert!(h.local_draft(&fresh).is_none());
    edit(&mut h, &fresh, &k, vec![commit("가")]);
    assert_eq!(h.local_draft(&fresh), Some("kept"));
}

#[test]
fn control_command_and_shift_enter_never_trigger_an_intent_or_clear_a_draft() {
    let (mut h, t, k) = typing();
    edit(&mut h, &t, &k, vec![text("pending")]);
    for m in [Modifiers::CTRL, Modifiers::COMMAND, Modifiers::SHIFT] {
        let mut input = press(Key::Enter);
        input.modifiers = m;
        for event in &mut input.events {
            if let Event::Key { modifiers, .. } = event {
                *modifiers = m;
            }
        }
        let out = read(&mut h, &t, &k, input);
        assert_eq!(out.action, Ok(None));
        assert!(out.frame.platform_output.commands.is_empty());
        assert_eq!(h.local_draft(&t).map(str::trim), Some("pending"));
    }
}
