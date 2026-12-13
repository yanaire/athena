use super::{open, ready, scoped};
use t3_mobile_state::{
    ThreadKey,
    history::*,
    timeline::{Reader, Scoped},
};

fn head(key: &ThreadKey) -> Head<'_> {
    Head {
        key,
        cursor: Some("one"),
        more: true,
        failed: false,
    }
}
fn item<'a>(key: &'a ThreadKey, id: &'a str, kind: Kind) -> Scoped<'a, Row<'a>> {
    scoped(
        key,
        Row {
            id,
            kind,
            eligible: true,
        },
    )
}
fn page<'a>(key: &'a ThreadKey, items: &'a [Scoped<'a, Row<'a>>]) -> Page<'a> {
    Page {
        key,
        items,
        serialized_units: 2 + items.len() * 100,
        more: true,
        earlier_user: false,
        next: Some("two"),
        detached: false,
    }
}

#[test]
fn explicit_press_sets_busy_and_failed_reads_do_not_auto_retry() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    assert_eq!(h.control(), Control::default());
    assert_eq!(h.begin().err(), Some(Error::Unavailable));
    h.replace(head(key)).unwrap();
    assert_eq!(h.control().button, Some(Button::Ready));
    let first = h.begin().unwrap();
    assert_eq!(first.cursor(), "one");
    assert_eq!(h.control().button, Some(Button::Loading));
    assert_eq!(h.begin().err(), Some(Error::Busy));
    h.failed(&first).unwrap();
    assert_eq!(
        h.control(),
        Control {
            button: Some(Button::Ready),
            notice: Some(Notice::ReadFailed)
        }
    );
    let second = h.begin().unwrap();
    assert_eq!(first.cursor(), second.cursor());
    assert_eq!(h.control().notice, None);
    assert_eq!(
        h.apply(&first, &[], page(key, &[])).err(),
        Some(Error::Stale)
    );
    assert_eq!(h.control().button, Some(Button::Loading));
    h.apply(
        &second,
        &[],
        Page {
            more: false,
            next: None,
            ..page(key, &[])
        },
    )
    .unwrap();
    assert_eq!(h.control(), Control::default());
    h.replace(Head {
        more: false,
        failed: true,
        ..head(key)
    })
    .unwrap();
    assert_eq!(
        h.control(),
        Control {
            button: None,
            notice: Some(Notice::ReadFailed)
        }
    );
}

#[test]
fn the_same_cursor_after_a_fresh_snapshot_is_not_the_same_request() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    h.replace(head(key)).unwrap();
    let first = h.begin().unwrap();
    h.replace(head(key)).unwrap();
    let next = h.begin().unwrap();
    assert_eq!(h.failed(&first), Err(Error::Stale));
    assert_eq!(
        h.apply(&first, &[], page(key, &[])).err(),
        Some(Error::Stale)
    );
    assert_eq!(h.control().button, Some(Button::Loading));
    let more = h
        .apply(&next, &[], page(key, &[]))
        .unwrap()
        .follow_up
        .unwrap();
    assert_eq!(more.cursor(), "two");
    assert_eq!(
        h.apply(&next, &[], page(key, &[])).err(),
        Some(Error::Stale)
    );
    h.failed(&more).unwrap();
    assert_eq!(h.begin().unwrap().cursor(), "two");
}

#[test]
fn interleaves_without_overwriting_live_values_or_revealing_hidden_payloads() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    h.replace(head(key)).unwrap();
    let token = h.begin().unwrap();
    let current = ["held", "b", "c", "d"].map(|id| scoped(key, id));
    let mut items = ["a", "a", "b", "hidden", "before-d", "d"].map(|id| item(key, id, Kind::Other));
    items[3].value.eligible = false;
    let plan = h
        .apply(
            &token,
            &current,
            Page {
                more: false,
                next: None,
                ..page(key, &items)
            },
        )
        .unwrap();
    assert_eq!(
        plan.order,
        [
            Slot::Current(0),
            Slot::Page(0),
            Slot::Current(1),
            Slot::Current(2),
            Slot::Page(4),
            Slot::Current(3)
        ]
    );
    assert!(plan.follow_up.is_none());
    assert_eq!(h.begin().err(), Some(Error::Unavailable));
}

#[test]
fn the_signal_can_bridge_agent_turns_and_notifications_but_not_the_final_page() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    for (kind, without_signal) in [
        (Kind::Other, true),
        (Kind::Notification, false),
        (
            Kind::User {
                human: true,
                steer: false,
            },
            false,
        ),
        (
            Kind::User {
                human: true,
                steer: true,
            },
            false,
        ),
        (
            Kind::User {
                human: false,
                steer: false,
            },
            false,
        ),
        (
            Kind::User {
                human: false,
                steer: true,
            },
            true,
        ),
    ] {
        for earlier_user in [false, true] {
            for more in [false, true] {
                h.replace(head(key)).unwrap();
                let token = h.begin().unwrap();
                let items = [item(key, "older", kind)];
                let result = h
                    .apply(
                        &token,
                        &[],
                        Page {
                            earlier_user,
                            more,
                            ..page(key, &items)
                        },
                    )
                    .unwrap();
                assert_eq!(
                    result.follow_up.is_some(),
                    more && (earlier_user || without_signal)
                );
                assert_eq!(result.order, [Slot::Page(0)]);
            }
        }
    }
}

#[test]
fn the_sixteenth_page_is_applied_but_the_next_requires_another_press() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    h.replace(head(key)).unwrap();
    let mut r = h.begin().unwrap();
    for index in 1..=16 {
        let cursor = index.to_string();
        let items = [item(key, "reply", Kind::Other)];
        let applied = h
            .apply(
                &r,
                &[],
                Page {
                    next: Some(&cursor),
                    ..page(key, &items)
                },
            )
            .unwrap();
        assert_eq!(applied.order, [Slot::Page(0)]);
        if index == 16 {
            assert!(applied.follow_up.is_none());
            assert_eq!(h.control().button, Some(Button::Ready));
        } else {
            r = applied.follow_up.unwrap();
        }
    }
    let again = h.begin().unwrap();
    assert_eq!(again.cursor(), "16");
    assert!(
        h.apply(&again, &[], page(key, &[]))
            .unwrap()
            .follow_up
            .is_some()
    );
}

#[test]
fn units_and_raw_rows_count_even_when_deduplicated_without_overflow() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    let cap = 8 * 1_048_576;
    for (count, serialized_units, continues) in [
        (3999, cap - 1, true),
        (4000, cap - 1, false),
        (1, cap, false),
        (1, usize::MAX, false),
    ] {
        h.replace(head(key)).unwrap();
        let token = h.begin().unwrap();
        let items = vec![item(key, "same", Kind::Other); count];
        let result = h
            .apply(
                &token,
                &[],
                Page {
                    serialized_units,
                    ..page(key, &items)
                },
            )
            .unwrap();
        assert_eq!(result.order, [Slot::Page(0)]);
        assert_eq!(result.follow_up.is_some(), continues);
    }
}

#[test]
fn no_cursor_no_advance_or_a_cycle_unlocks_without_committing_the_bad_page() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let mut h = app.history(&reader).unwrap();
    for next in [None, Some(""), Some("  "), Some("one")] {
        h.replace(head(key)).unwrap();
        let token = h.begin().unwrap();
        assert_eq!(
            h.apply(
                &token,
                &[],
                Page {
                    next,
                    ..page(key, &[])
                }
            )
            .err(),
            Some(Error::DidNotAdvance)
        );
        assert_eq!(
            h.control(),
            Control {
                button: Some(Button::Ready),
                notice: Some(Notice::DidNotAdvance)
            }
        );
    }
    let first = h.begin().unwrap();
    let second = h
        .apply(&first, &[], page(key, &[]))
        .unwrap()
        .follow_up
        .unwrap();
    assert_eq!(
        h.apply(
            &second,
            &[],
            Page {
                next: Some("one"),
                ..page(key, &[])
            }
        )
        .err(),
        Some(Error::DidNotAdvance)
    );
    assert_eq!(h.begin().unwrap().cursor(), "two");
    assert_eq!(
        h.replace(Head {
            cursor: None,
            ..head(key)
        }),
        Err(Error::DidNotAdvance)
    );
    assert!(h.control().button.is_none());
}

#[test]
fn rejects_wrong_thread_detached_pages_and_ambiguous_current_rows() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let other = ThreadKey::new("other", "chat").unwrap();
    let mut h = app.history(&reader).unwrap();
    h.replace(head(key)).unwrap();
    let wrong = [item(&other, "a", Kind::Other)];
    let repeated = [scoped(key, "a"); 2];
    let foreign = [scoped(&other, "a")];
    let empty_id = [item(key, "", Kind::Other)];
    for (current, next, problem) in [
        (&[][..], page(&other, &[]), Error::Foreign),
        (&[][..], page(key, &wrong), Error::Foreign),
        (&foreign[..], page(key, &[]), Error::Foreign),
        (&repeated[..], page(key, &[]), Error::Invalid),
        (&[][..], page(key, &empty_id), Error::Invalid),
        (
            &[][..],
            Page {
                detached: true,
                ..page(key, &[])
            },
            Error::Invalid,
        ),
    ] {
        let token = h.begin().unwrap();
        assert_eq!(token.cursor(), "one");
        assert_eq!(h.apply(&token, current, next).err(), Some(problem));
        assert_eq!(h.control().notice, Some(Notice::InvalidPage));
    }
}

#[test]
fn rebind_guest_and_environment_round_trip_forget_the_old_cursor() {
    let (mut app, visit, reader) = ready();
    let key = visit.key();
    let old = {
        let mut h = app.history(&reader).unwrap();
        h.replace(head(key)).unwrap();
        h.begin().unwrap()
    };
    assert!(app.bind_timeline(&visit, Reader::Guest).is_none());
    assert!(app.history(&reader).is_none());
    let b = open(&mut app, "b");
    let other = app.bind_timeline(&b, Reader::Observer).unwrap();
    assert_eq!(app.history(&other).unwrap().control(), Control::default());
    let a = open(&mut app, "a");
    let new = app.bind_timeline(&a, Reader::Operator).unwrap();
    assert!(app.history(&reader).is_none());
    let mut h = app.history(&new).unwrap();
    assert_eq!(h.control(), Control::default());
    h.replace(head(key)).unwrap();
    let latest = h.begin().unwrap();
    assert_eq!(h.apply(&old, &[], page(key, &[])).err(), Some(Error::Stale));
    assert_eq!(h.control().button, Some(Button::Loading));
    h.failed(&latest).unwrap();
}
