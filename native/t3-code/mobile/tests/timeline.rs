use std::time::Duration;
use t3_mobile_state::{timeline::*, *};

fn live(key: &ThreadKey) -> Frame<'_> {
    Frame {
        key,
        environment: None,
        read: Readiness {
            loading_connections: false,
            registered: true,
            cache_read: true,
            connection: Connection::Connected,
            shell: Shell::Live,
            shell_error: false,
            detail: Detail::Live,
            detail_error: None,
        },
        selected: Some(Selection {
            key,
            archived_or_deleted: false,
        }),
        listed: true,
        removed_by_shell: false,
        focused: true,
        has_inspector: false,
    }
}

fn open(app: &mut MobileState, env: &str) -> Visit<ThreadKey> {
    let visit = app.open_thread(ThreadKey::new(env, "chat").unwrap(), Origin::Explicit);
    assert!(app.observe(&visit, Duration::ZERO, &live(visit.key())));
    visit
}

fn ready() -> (MobileState, Visit<ThreadKey>, Visit<Reader>) {
    let mut app = MobileState::default();
    assert!(app.try_hide_splash(Duration::ZERO, true, Some(&[])));
    let visit = open(&mut app, "a");
    let reader = app.bind_timeline(&visit, Reader::Operator).unwrap();
    (app, visit, reader)
}

fn scoped<T>(key: &ThreadKey, value: T) -> Scoped<'_, T> {
    Scoped { key, value }
}

fn empty(key: &ThreadKey) -> Snapshot<'_> {
    Snapshot {
        key,
        entries: &[],
        runs: &[],
        notices: None,
        suggestions: &[],
    }
}

fn user<'a>(id: &'a str, text: &'a str, creator: Creator<'a>) -> Message<'a> {
    Message {
        id,
        content: Body::Text(text),
        sender: Sender::User {
            creator,
            steer: false,
        },
        attachments: false,
    }
}

fn bubble<'a>(line: &Line<'a>) -> Bubble<'a> {
    let Line::Bubble(value) = line else {
        panic!("not a bubble")
    };
    *value
}

const LEGACY: &str = "[Triggered by schedule task: 이름]\r\n\r\n내용";
const BOOTSTRAP: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

#[test]
fn distinguishes_host_guest_agent_and_scheduled_content() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let entries = [
        user("a", LEGACY, Creator::Human),
        user(
            "scheduled-task-message:x:y:1:manual",
            LEGACY,
            Creator::Human,
        ),
        user("b", LEGACY, Creator::Agent),
        user("c", LEGACY, Creator::Scheduled),
        user("d", "도우미", Creator::Agent),
        user("e", "앱", Creator::ServerAgent),
        user(
            "f",
            "private provider envelope",
            Creator::Guest {
                name: "초대",
                words: "제 말",
            },
        ),
    ]
    .map(|m| scoped(key, Entry::Message(m)));
    let feed = app
        .timeline(
            &ticket,
            Snapshot {
                entries: &entries,
                ..empty(key)
            },
        )
        .unwrap();
    let actual = feed
        .lines
        .iter()
        .map(|line| {
            let b = bubble(line);
            (b.role, b.body)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [
            (Role::User, Body::Text(LEGACY)),
            (Role::Automation, Body::Text("내용")),
            (Role::Automation, Body::Text("내용")),
            (Role::Automation, Body::Text(LEGACY)),
            (Role::Agent, Body::Text("도우미")),
            (Role::T3Code, Body::Text("앱")),
            (Role::Guest { name: "초대" }, Body::Text("제 말")),
        ]
    );
}

#[test]
fn keeps_examples_and_structured_placeholders_separate_from_bootstrap_text() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let tagged = format!("Ultrathink:\u{feff}\n{BOOTSTRAP}");
    let literal = format!("예시: {BOOTSTRAP}");
    let entries = [
        user("a", "t3-context: 문법 예시", Creator::Human),
        Message {
            content: Body::Structured,
            ..user("b", "", Creator::Human)
        },
        Message {
            attachments: true,
            ..user("c", &tagged, Creator::Human)
        },
        user("d", &literal, Creator::Human),
    ]
    .map(|m| scoped(key, Entry::Message(m)));
    let feed = app
        .timeline(
            &ticket,
            Snapshot {
                entries: &entries,
                ..empty(key)
            },
        )
        .unwrap();
    assert_eq!(
        bubble(&feed.lines[0]).body,
        Body::Text("t3-context: 문법 예시")
    );
    assert_eq!(bubble(&feed.lines[1]).body, Body::Structured);
    assert!(bubble(&feed.lines[2]).attachments);
    assert_eq!(bubble(&feed.lines[2]).body, Body::Text(""));
    assert_eq!(bubble(&feed.lines[3]).body, Body::Text(&literal));
}

#[test]
fn hides_only_empty_withdrawn_replies_and_recognizes_only_bare_user_compaction() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let reply = Message {
        sender: Sender::Assistant {
            streaming: false,
            cancelled: true,
        },
        ..user("a", "", Creator::Human)
    };
    let entries = [
        reply,
        Message {
            id: "b",
            attachments: true,
            ..reply
        },
        Message {
            id: "c",
            content: Body::Text(" "),
            ..reply
        },
        Message {
            id: "d",
            content: Body::Text("/compact"),
            sender: Sender::Assistant {
                streaming: true,
                cancelled: false,
            },
            ..reply
        },
        user("e", "  /COMPACT ", Creator::Human),
        Message {
            attachments: true,
            ..user("f", "/compact", Creator::Human)
        },
    ]
    .map(|m| scoped(key, Entry::Message(m)));
    let feed = app
        .timeline(
            &ticket,
            Snapshot {
                entries: &entries,
                ..empty(key)
            },
        )
        .unwrap();
    assert_eq!(feed.lines.len(), 5);
    assert!(bubble(&feed.lines[0]).attachments);
    assert_eq!(bubble(&feed.lines[1]).body, Body::Text(" "));
    assert_eq!(bubble(&feed.lines[2]).role, Role::Assistant);
    assert!(bubble(&feed.lines[2]).streaming);
    assert_eq!(feed.lines[3], Line::Compaction);
    assert_eq!(bubble(&feed.lines[4]).role, Role::User);
}

#[test]
fn groups_only_direct_neighbors_and_ends_steering_at_a_boundary() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let steer = |id| {
        Entry::Message(Message {
            sender: Sender::User {
                creator: Creator::Human,
                steer: true,
            },
            ..user(id, "내용", Creator::Human)
        })
    };
    let entries = [
        Entry::Message(user("a", "앞", Creator::Human)),
        steer("b"),
        steer("c"),
        Entry::Boundary,
        steer("d"),
        Entry::Message(user("e", "도우미", Creator::Agent)),
        steer("f"),
    ]
    .map(|e| scoped(key, e));
    let feed = app
        .timeline(
            &ticket,
            Snapshot {
                entries: &entries,
                ..empty(key)
            },
        )
        .unwrap();
    assert_eq!(
        feed.lines
            .iter()
            .map(|line| {
                let b = bubble(line);
                (
                    b.grouped_with_previous,
                    b.grouped_with_next,
                    b.continues_steer,
                )
            })
            .collect::<Vec<_>>(),
        [
            (false, true, false),
            (true, true, false),
            (true, false, true),
            (false, false, false),
            (false, false, false),
            (false, false, false),
        ]
    );
}

const FAILED: Evidence = Evidence::FailedError {
    code: "workspace_preparation_failed",
};
const INTERRUPTED: Evidence = Evidence::InterruptedCommand {
    label: "Preparing workspace",
};
const SETUP: Run = Run {
    id: "run",
    state: RunState::Failed,
    started: false,
    preparation: Preparation::Worktree,
};
const NOTICES: Notices = Notices {
    pending_approvals: 2,
    pending_input: true,
};
const GUEST: Suggestion = Suggestion {
    pending: true,
    guest_name: Some("초대"),
    words: "의견",
};

#[test]
fn a_setup_failure_is_not_an_approval_or_input_request() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let entries = [
        Entry::Message(user(
            "example",
            "workspace_preparation_failed Preparing workspace",
            Creator::Human,
        )),
        Entry::Preparation {
            run_id: Some("run"),
            evidence: FAILED,
        },
    ]
    .map(|e| scoped(key, e));
    let runs = [scoped(key, SETUP)];
    let data = || Snapshot {
        entries: &entries,
        runs: &runs,
        ..empty(key)
    };
    let feed = app.timeline(&ticket, data()).unwrap();
    assert_eq!(feed.notices, Notices::default());
    assert_eq!(feed.lines.len(), 2);
    assert_eq!(bubble(&feed.lines[0]).role, Role::User);
    assert_eq!(
        feed.lines[1],
        Line::WorkspacePreparation { retryable: true }
    );
    let combined = app
        .timeline(
            &ticket,
            Snapshot {
                notices: Some(scoped(key, NOTICES)),
                ..data()
            },
        )
        .unwrap();
    assert_eq!(combined.lines, feed.lines);
    assert_eq!(combined.notices, NOTICES);
}

#[test]
fn retry_needs_the_stopped_run_and_its_own_exact_setup_evidence() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let interrupted = Run {
        state: RunState::Interrupted,
        ..SETUP
    };
    for (run, id, evidence, expected) in [
        (SETUP, Some("run"), FAILED, true),
        (
            Run {
                preparation: Preparation::Other,
                ..SETUP
            },
            Some("run"),
            FAILED,
            true,
        ),
        (
            Run {
                preparation: Preparation::None,
                ..SETUP
            },
            Some("run"),
            FAILED,
            false,
        ),
        (
            SETUP,
            Some("run"),
            Evidence::FailedError { code: "other" },
            false,
        ),
        (SETUP, None, FAILED, false),
        (SETUP, Some("other"), FAILED, false),
        (SETUP, Some("run"), INTERRUPTED, false),
        (interrupted, Some("run"), INTERRUPTED, true),
        (
            interrupted,
            Some("run"),
            Evidence::InterruptedCommand {
                label: "Preparing workspace ",
            },
            false,
        ),
        (
            Run {
                started: true,
                ..interrupted
            },
            Some("run"),
            INTERRUPTED,
            false,
        ),
        (
            Run {
                preparation: Preparation::Other,
                ..interrupted
            },
            Some("run"),
            INTERRUPTED,
            false,
        ),
        (
            Run {
                state: RunState::Other,
                ..SETUP
            },
            Some("run"),
            FAILED,
            false,
        ),
    ] {
        let entries = [scoped(
            key,
            Entry::Preparation {
                run_id: id,
                evidence,
            },
        )];
        let runs = [scoped(key, run)];
        let feed = app
            .timeline(
                &ticket,
                Snapshot {
                    entries: &entries,
                    runs: &runs,
                    ..empty(key)
                },
            )
            .unwrap();
        assert_eq!(
            feed.lines,
            [Line::WorkspacePreparation {
                retryable: expected
            }]
        );
    }
}

#[test]
fn owner_proposals_follow_the_transcript_and_cannot_follow_an_observer() {
    let (mut app, visit, ticket) = ready();
    let key = visit.key();
    let entries = [scoped(
        key,
        Entry::Message(user("a", "내용", Creator::Human)),
    )];
    let suggestions = [
        GUEST,
        Suggestion {
            pending: false,
            words: "정리됨",
            ..GUEST
        },
        Suggestion {
            guest_name: None,
            words: "다음",
            ..GUEST
        },
    ]
    .map(|s| scoped(key, s));
    let data = || Snapshot {
        entries: &entries,
        suggestions: &suggestions,
        ..empty(key)
    };
    let feed = app.timeline(&ticket, data()).unwrap();
    assert!(!feed.read_only);
    assert_eq!(feed.lines.len(), 3);
    assert_eq!(bubble(&feed.lines[0]).body, Body::Text("내용"));
    assert_eq!(
        feed.lines[1..],
        [
            Line::GuestPending {
                name: Some("초대"),
                words: "의견"
            },
            Line::GuestPending {
                name: None,
                words: "다음"
            }
        ]
    );
    let observer = app.bind_timeline(&visit, Reader::Observer).unwrap();
    assert_eq!(
        app.timeline(&ticket, data()).err(),
        Some(FeedError::StaleVisit)
    );
    assert_eq!(
        app.timeline(&observer, data()).err(),
        Some(FeedError::PrivateSuggestions)
    );
    let fresh = app
        .timeline(
            &observer,
            Snapshot {
                notices: Some(scoped(key, NOTICES)),
                ..empty(key)
            },
        )
        .unwrap();
    assert!(fresh.read_only && fresh.lines.is_empty());
    assert_eq!(fresh.notices, NOTICES);
}

#[test]
fn guest_and_return_revoke_prior_reads_even_on_the_same_chat() {
    let (mut app, visit, ticket) = ready();
    let key = visit.key();
    let proposals = [scoped(key, GUEST)];
    let full = || Snapshot {
        notices: Some(scoped(key, NOTICES)),
        suggestions: &proposals,
        ..empty(key)
    };
    assert_eq!(app.timeline(&ticket, full()).unwrap().lines.len(), 1);
    assert!(app.bind_timeline(&visit, Reader::Guest).is_none());
    assert_eq!(
        app.timeline(&ticket, full()).err(),
        Some(FeedError::StaleVisit)
    );
    let fresh = app.bind_timeline(&visit, Reader::Operator).unwrap();
    assert_eq!(
        app.timeline(&ticket, full()).err(),
        Some(FeedError::StaleVisit)
    );
    let feed = app.timeline(&fresh, empty(key)).unwrap();
    assert!(feed.lines.is_empty());
    assert_eq!(feed.notices, Notices::default());
}

#[test]
fn an_environment_round_trip_and_stale_rebind_do_not_reuse_a_visit() {
    let (mut app, a, old) = ready();
    let b = open(&mut app, "b");
    let other = app.bind_timeline(&b, Reader::Operator).unwrap();
    assert_eq!(
        app.timeline(&old, empty(a.key())).err(),
        Some(FeedError::StaleVisit)
    );
    assert_eq!(
        app.timeline(&other, empty(a.key())).err(),
        Some(FeedError::WrongThread)
    );
    let again = open(&mut app, "a");
    let fresh = app.bind_timeline(&again, Reader::Operator).unwrap();
    assert!(app.bind_timeline(&a, Reader::Guest).is_none());
    assert!(app.timeline(&fresh, empty(again.key())).is_ok());
    assert_eq!(
        app.timeline(&old, empty(again.key())).err(),
        Some(FeedError::StaleVisit)
    );
    app.home();
    assert_eq!(
        app.timeline(&fresh, empty(a.key())).err(),
        Some(FeedError::StaleVisit)
    );
}

#[test]
fn the_foreground_chat_requires_a_new_ticket_after_focus_or_selection_loss() {
    let mut app = MobileState::default();
    let visit = open(&mut app, "a");
    assert!(app.bind_timeline(&visit, Reader::Operator).is_none());
    assert!(app.try_hide_splash(Duration::ZERO, true, Some(&[])));
    let key = visit.key();
    for hidden in [
        Frame {
            focused: false,
            ..live(key)
        },
        Frame {
            selected: None,
            ..live(key)
        },
    ] {
        let ticket = app.bind_timeline(&visit, Reader::Operator).unwrap();
        let now = Duration::from_secs(1);
        assert!(app.observe(&visit, now, &live(key)));
        assert!(!app.observe(&visit, Duration::ZERO, &hidden));
        assert!(app.timeline(&ticket, empty(key)).is_ok());
        assert!(app.observe(&visit, now, &hidden));
        assert!(app.bind_timeline(&visit, Reader::Operator).is_none());
        assert!(app.observe(&visit, now, &live(key)));
        assert_eq!(
            app.timeline(&ticket, empty(key)).err(),
            Some(FeedError::StaleVisit)
        );
    }
}

#[test]
fn rejects_foreign_rows_in_every_section_and_conflicting_ids() {
    let (app, visit, ticket) = ready();
    let key = visit.key();
    let other = ThreadKey::new("a", "other").unwrap();
    let wrong = ThreadKey::new("other", "chat").unwrap();
    let entry = Entry::Message(user("a", "내용", Creator::Human));
    let foreign_entries = [scoped(&other, entry)];
    let foreign_runs = [scoped(&wrong, SETUP)];
    let foreign_guests = [scoped(&wrong, GUEST)];
    for data in [
        Snapshot {
            entries: &foreign_entries,
            ..empty(key)
        },
        Snapshot {
            runs: &foreign_runs,
            ..empty(key)
        },
        Snapshot {
            notices: Some(scoped(&other, NOTICES)),
            ..empty(key)
        },
        Snapshot {
            suggestions: &foreign_guests,
            ..empty(key)
        },
    ] {
        assert_eq!(
            app.timeline(&ticket, data).err(),
            Some(FeedError::WrongThread)
        );
    }
    let repeated = [scoped(key, entry); 2];
    let runs = [scoped(key, SETUP); 2];
    let anonymous = [scoped(
        key,
        Entry::Message(user("", "내용", Creator::Human)),
    )];
    for data in [
        Snapshot {
            entries: &repeated,
            ..empty(key)
        },
        Snapshot {
            runs: &runs,
            ..empty(key)
        },
        Snapshot {
            entries: &anonymous,
            ..empty(key)
        },
    ] {
        assert_eq!(
            app.timeline(&ticket, data).err(),
            Some(FeedError::AmbiguousId)
        );
    }
}

#[path = "timeline/pending.rs"]
mod pending;

#[path = "timeline/history.rs"]
mod history;
