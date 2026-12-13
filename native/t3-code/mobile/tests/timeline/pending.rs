use super::*;

fn local(id: &str) -> LocalMessage<'_> {
    LocalMessage {
        id,
        content: Body::Text(id),
        attachments: false,
    }
}

fn ack(id: &str, sequence: Option<u64>) -> Receipt<'_> {
    Receipt {
        message: local(id),
        sequence,
    }
}

#[test]
fn suppresses_caught_up_receipts_even_after_rollback_or_pagination() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let acknowledgments = [
        ack("behind", Some(4)),
        ack("exact", Some(5)),
        ack("rolled-back", None),
        ack("folded", None),
        ack("waiting", Some(6)),
        ack("legacy", None),
    ]
    .map(|r| scoped(key, r));
    let ids = [scoped(key, "rolled-back")];
    let hidden = [scoped(key, "folded")];
    let read = LocalRead {
        sequence: 5,
        acknowledged: &acknowledgments,
        projected_ids: &ids,
        hidden_feed_ids: &hidden,
        ..LocalRead::empty(key)
    };
    let feed = app.pending_timeline(&ticket, empty(key), read).unwrap();
    assert_eq!(feed.lines.len(), 3);
    assert_eq!(bubble(&feed.lines[0]).body, Body::Text("waiting"));
    assert_eq!(bubble(&feed.lines[1]).body, Body::Text("legacy"));
    assert_eq!(
        bubble(&feed.lines[1]).delivery,
        Some(Delivery::Acknowledged)
    );
    assert_eq!(
        feed.lines[2],
        Line::PendingTurn {
            phase: Phase::Starting,
            fold: true
        }
    );
}

#[test]
fn orders_receipts_then_unsent_messages_then_activity_and_guest_proposals() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let receipts = ["first", "second"].map(|id| scoped(key, ack(id, None)));
    let queued = ["second", "third"].map(|id| scoped(key, local(id)));
    let suggestions = [scoped(key, GUEST)];
    let read = LocalRead {
        acknowledged: &receipts,
        queued: &queued,
        ..LocalRead::empty(key)
    };
    let feed = app
        .pending_timeline(
            &ticket,
            Snapshot {
                suggestions: &suggestions,
                ..empty(key)
            },
            read,
        )
        .unwrap();
    assert_eq!(feed.lines.len(), 5);
    let first = bubble(&feed.lines[0]);
    assert_eq!(first.delivery, Some(Delivery::Acknowledged));
    assert_eq!(first.body, Body::Text("first"));
    let second = bubble(&feed.lines[1]);
    assert_eq!(second.body, Body::Text("second"));
    assert_eq!(second.delivery, Some(Delivery::Queued { show_label: true }));
    assert!(second.grouped_with_previous && second.grouped_with_next);
    let third = bubble(&feed.lines[2]);
    assert_eq!(third.body, Body::Text("third"));
    assert_eq!(third.delivery, Some(Delivery::Queued { show_label: false }));
    assert_eq!(
        feed.lines[3],
        Line::PendingTurn {
            phase: Phase::Sending,
            fold: true
        }
    );
    assert!(matches!(feed.lines[4], Line::GuestPending { .. }));
}

#[test]
fn the_first_prompt_keeps_its_local_attachment_until_echo_without_duplicate_activity() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let creation = Some(scoped(
        key,
        LocalMessage {
            attachments: true,
            ..local("new")
        },
    ));
    let read = || LocalRead {
        creation,
        ..LocalRead::empty(key)
    };
    let entries = [
        Entry::Message(user("new", "new", Creator::Human)),
        Entry::Message(user("older", "older", Creator::Human)),
    ]
    .map(|e| scoped(key, e));
    let feed = app
        .pending_timeline(
            &ticket,
            Snapshot {
                entries: &entries,
                ..empty(key)
            },
            read(),
        )
        .unwrap();
    assert_eq!(feed.lines.len(), 2);
    assert!(bubble(&feed.lines[0]).attachments);
    assert_eq!(bubble(&feed.lines[0]).delivery, Some(Delivery::Creation));
    assert_eq!(bubble(&feed.lines[1]).body, Body::Text("older"));

    let initial = app.pending_timeline(&ticket, empty(key), read()).unwrap();
    assert_eq!(initial.lines.len(), 1);
    assert!(bubble(&initial.lines[0]).attachments);
    let echoed = [scoped(
        key,
        Entry::Message(user("new", "uploaded", Creator::Human)),
    )];
    let projected = [scoped(key, "new")];
    let feed = app
        .pending_timeline(
            &ticket,
            Snapshot {
                entries: &echoed,
                ..empty(key)
            },
            LocalRead {
                projected_ids: &projected,
                ..read()
            },
        )
        .unwrap();
    assert_eq!(feed.lines.len(), 1);
    let server = bubble(&feed.lines[0]);
    assert_eq!(server.body, Body::Text("uploaded"));
    assert!(!server.attachments && server.delivery.is_none());
}

#[test]
fn visible_and_folded_feed_ids_suppress_queue_without_overwriting_the_server() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let queued = ["visible", "hidden"].map(|id| scoped(key, local(id)));
    let entries = [scoped(
        key,
        Entry::Message(user("visible", "sent", Creator::Human)),
    )];
    let hidden = [scoped(key, "hidden")];
    let read = LocalRead {
        queued: &queued,
        hidden_feed_ids: &hidden,
        ..LocalRead::empty(key)
    };
    let feed = app
        .pending_timeline(
            &ticket,
            Snapshot {
                entries: &entries,
                ..empty(key)
            },
            read,
        )
        .unwrap();
    assert_eq!(feed.lines.len(), 1);
    assert_eq!(bubble(&feed.lines[0]).body, Body::Text("sent"));
    assert_eq!(bubble(&feed.lines[0]).delivery, None);
}

#[test]
fn active_work_suppresses_duplicate_placeholders_and_zen_omits_the_fold_only() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let queued = [scoped(key, local("a"))];
    for activity in [Activity::Idle, Activity::Thinking, Activity::WorkingFold] {
        for zen in [false, true] {
            let read = LocalRead {
                queued: &queued,
                activity,
                zen,
                ..LocalRead::empty(key)
            };
            let feed = app.pending_timeline(&ticket, empty(key), read).unwrap();
            let idle = activity == Activity::Idle;
            assert_eq!(
                bubble(&feed.lines[0]).delivery,
                Some(Delivery::Queued {
                    show_label: zen || !idle
                })
            );
            if idle {
                assert_eq!(
                    feed.lines[1..],
                    [Line::PendingTurn {
                        phase: Phase::Sending,
                        fold: !zen
                    }]
                );
            } else {
                assert_eq!(feed.lines.len(), 1);
            }
        }
    }
}

#[test]
fn compaction_stays_a_pending_bubble_without_a_sending_label_until_projected() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let queued = [scoped(
        key,
        LocalMessage {
            content: Body::Text(" /Compact "),
            ..local("a")
        },
    )];
    let read = || LocalRead {
        queued: &queued,
        ..LocalRead::empty(key)
    };
    let feed = app.pending_timeline(&ticket, empty(key), read()).unwrap();
    assert_eq!(feed.lines.len(), 1);
    assert_eq!(bubble(&feed.lines[0]).body, Body::Text(" /Compact "));
    let compact = [scoped(
        key,
        Entry::Message(user("a", " /Compact ", Creator::Human)),
    )];
    let feed = app
        .pending_timeline(
            &ticket,
            Snapshot {
                entries: &compact,
                ..empty(key)
            },
            read(),
        )
        .unwrap();
    assert_eq!(feed.lines, [Line::Compaction]);
}

#[test]
fn filters_account_wide_receipts_but_rejects_foreign_detail_or_queue_inputs() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let wrong = ThreadKey::new("b", "chat").unwrap();
    let other = ThreadKey::new("a", "other").unwrap();
    let receipts = [
        scoped(&wrong, ack("a", None)),
        scoped(&other, ack("a", None)),
    ];
    let read = LocalRead {
        acknowledged: &receipts,
        ..LocalRead::empty(key)
    };
    let feed = app.pending_timeline(&ticket, empty(key), read).unwrap();
    assert!(feed.lines.is_empty());
    let foreign_ids = [scoped(&wrong, "a")];
    let foreign_row = [scoped(&other, local("b"))];
    for read in [
        LocalRead::empty(&wrong),
        LocalRead {
            projected_ids: &foreign_ids,
            ..LocalRead::empty(key)
        },
        LocalRead {
            hidden_feed_ids: &foreign_ids,
            ..LocalRead::empty(key)
        },
        LocalRead {
            queued: &foreign_row,
            ..LocalRead::empty(key)
        },
        LocalRead {
            creation: Some(foreign_row[0]),
            ..LocalRead::empty(key)
        },
    ] {
        assert_eq!(
            app.pending_timeline(&ticket, empty(key), read).err(),
            Some(FeedError::WrongThread)
        );
    }
}

#[test]
fn rejects_ambiguous_sources_and_conflicting_attachment_anchors() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let repeated = [scoped(key, local("a")); 2];
    let acknowledgments = [scoped(key, ack("a", None)); 2];
    let blank = [scoped(key, "")];
    for read in [
        LocalRead {
            queued: &repeated,
            ..LocalRead::empty(key)
        },
        LocalRead {
            acknowledged: &acknowledgments,
            ..LocalRead::empty(key)
        },
        LocalRead {
            hidden_feed_ids: &blank,
            ..LocalRead::empty(key)
        },
        LocalRead {
            creation: Some(repeated[0]),
            queued: &repeated[..1],
            ..LocalRead::empty(key)
        },
    ] {
        assert_eq!(
            app.pending_timeline(&ticket, empty(key), read).err(),
            Some(FeedError::AmbiguousId)
        );
    }
    let creation = Some(scoped(
        key,
        LocalMessage {
            attachments: true,
            ..local("a")
        },
    ));
    for alternate in [
        user("a", "other", Creator::Human),
        user("a", "a", Creator::Agent),
    ] {
        let entries = [scoped(key, Entry::Message(alternate))];
        let read = LocalRead {
            creation,
            ..LocalRead::empty(key)
        };
        assert_eq!(
            app.pending_timeline(
                &ticket,
                Snapshot {
                    entries: &entries,
                    ..empty(key)
                },
                read
            )
            .err(),
            Some(FeedError::AmbiguousId)
        );
    }
}

#[test]
fn a_late_private_queue_cannot_follow_the_reader_or_an_environment_round_trip() {
    let (mut app, visit, ticket) = ready();
    let key = visit.key();
    let queued = [scoped(
        key,
        LocalMessage {
            content: Body::Structured,
            ..local("note")
        },
    )];
    let read = || LocalRead {
        queued: &queued,
        ..LocalRead::empty(key)
    };
    let first = app.pending_timeline(&ticket, empty(key), read()).unwrap();
    assert_eq!(bubble(&first.lines[0]).body, Body::Structured);
    let observer = app.bind_timeline(&visit, Reader::Observer).unwrap();
    assert_eq!(
        app.pending_timeline(&observer, empty(key), read()).err(),
        Some(FeedError::PrivatePending)
    );
    assert!(app.bind_timeline(&visit, Reader::Guest).is_none());
    assert_eq!(
        app.pending_timeline(&ticket, empty(key), read()).err(),
        Some(FeedError::StaleVisit)
    );
    let other = open(&mut app, "b");
    let current = app.bind_timeline(&other, Reader::Operator).unwrap();
    assert_eq!(
        app.pending_timeline(&current, empty(other.key()), read())
            .err(),
        Some(FeedError::WrongThread)
    );
    let again = open(&mut app, "a");
    let now = app.bind_timeline(&again, Reader::Operator).unwrap();
    assert_eq!(
        app.pending_timeline(&ticket, empty(key), read()).err(),
        Some(FeedError::StaleVisit)
    );
    assert!(
        app.timeline(&now, empty(again.key()))
            .unwrap()
            .lines
            .is_empty()
    );
}
