use t3_mobile_state::{
    Connection, Environment, MobileState, Origin, Scene, Shell, Source, ThreadKey, ThreadView,
    home::*,
};

fn env(id: &str) -> Environment {
    Environment {
        id: id.into(),
        source: Source::Direct,
        enabled: true,
        cache_read: true,
    }
}

fn row(env: &str, id: &str) -> HomeThread {
    HomeThread {
        key: ThreadKey::new(env, id).unwrap(),
        title: id.into(),
        project: "p".into(),
        lineage: Lineage::Listed,
        archived: false,
        continues_as: None,
        activity: Activity::default(),
        placement: Placement::default(),
    }
}

fn snapshot<'a>(environment: &'a Environment, threads: &'a [HomeThread]) -> Snapshot<'a> {
    Snapshot {
        environment,
        shell: Shell::Live,
        connection: Connection::Connected,
        supports_settlement: true,
        supports_snooze: true,
        threads,
    }
}

fn expanded() -> Filter<'static> {
    Filter {
        working_expanded: Some(true),
        settled_expanded: true,
        snoozed_expanded: true,
        ..Default::default()
    }
}

fn ids<'a>(layout: &Layout<'a>) -> Vec<&'a str> {
    layout
        .rows
        .iter()
        .map(|row| row.thread.key.thread())
        .collect()
}

#[test]
fn same_id_stays_scoped_from_cached_home_selection_to_chat() {
    let west = env("west");
    let east = env("east");
    let mut west_rows = [row("west", "same")];
    west_rows[0].activity.runtime = Runtime::Running;
    let east_rows = [row("east", "same")];
    let cached = Snapshot {
        shell: Shell::Cached,
        connection: Connection::Offline,
        ..snapshot(&west, &west_rows)
    };
    let snapshots = [cached, snapshot(&east, &east_rows)];
    let mut app = MobileState::default();
    let layout = project(&snapshots, expanded(), 0, str::cmp).unwrap();
    assert_eq!(ids(&layout), ["same", "same"]);
    assert_eq!(layout.rows[0].source, Shell::Live);
    let work = &layout.rows[1];
    assert_eq!(
        (work.source, work.status, work.group),
        (Shell::Cached, RowStatus::Offline, Group::Working)
    );
    let held = app.hold_home_rows().unwrap();
    assert!(!app.try_hide_splash(
        std::time::Duration::ZERO,
        true,
        Some(&[west.clone(), east.clone()])
    ));
    drop(held);
    assert!(app.try_hide_splash(
        std::time::Duration::ZERO,
        true,
        Some(&[west.clone(), east.clone()])
    ));
    let visit = app.open_thread(work.thread.key.clone(), Origin::Explicit);
    assert_eq!(visit.key().environment(), "west");
    assert_eq!(
        app.scene(),
        Scene::Thread(&west_rows[0].key, ThreadView::Opening)
    );

    let only_east = Filter {
        projects: Some(&[("east", "p")]),
        ..expanded()
    };
    let result = project(&snapshots, only_east, 0, str::cmp).unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0].thread.key, east_rows[0].key);
}

#[test]
fn no_mixed_snapshots_or_foreign_keys() {
    let west = env("west");
    let duplicate = [row("west", "same"), row("west", "same")];
    let one = snapshot(&west, &duplicate[0..1]);
    assert_eq!(
        project(&[one, one], expanded(), 0, str::cmp).unwrap_err(),
        InvalidSnapshot::DuplicateEnvironment
    );
    assert_eq!(
        project(&[snapshot(&west, &duplicate)], expanded(), 0, str::cmp).unwrap_err(),
        InvalidSnapshot::DuplicateThread
    );
    assert_eq!(
        project(
            &[snapshot(&west, &[row("other", "same")])],
            expanded(),
            0,
            str::cmp
        )
        .unwrap_err(),
        InvalidSnapshot::WrongEnvironment
    );
    let disabled = Environment {
        enabled: false,
        ..west.clone()
    };
    for snapshot in [
        Snapshot {
            environment: &disabled,
            ..one
        },
        Snapshot {
            shell: Shell::Empty,
            ..one
        },
    ] {
        assert!(
            project(&[snapshot], expanded(), 0, str::cmp)
                .unwrap()
                .rows
                .is_empty()
        );
    }
}

#[test]
fn only_visible_continuations_replace_the_departed_copy() {
    let west = env("west");
    let east = env("east");
    let mut rows = [
        "old",
        "fork",
        "child",
        "side",
        "step",
        "delegated",
        "archived",
    ]
    .map(|id| row("west", id));
    rows[0].continues_as = ThreadKey::new("east", "new");
    for (r, lineage) in rows[1..].iter_mut().zip([
        Lineage::Fork,
        Lineage::Subagent,
        Lineage::SideChat,
        Lineage::WorkflowStep,
        Lineage::UnderListedParent,
    ]) {
        r.lineage = lineage;
    }
    rows[6].archived = true;
    let next = [row("east", "new")];
    let snapshots = [snapshot(&west, &rows), snapshot(&east, &next)];
    assert_eq!(
        ids(&project(&snapshots, expanded(), 0, str::cmp).unwrap()),
        ["fork", "new"]
    );
    let filter = Filter {
        environment: Some("west"),
        ..expanded()
    };
    assert_eq!(
        ids(&project(&snapshots, filter, 0, str::cmp).unwrap()),
        ["fork", "old"]
    );
}

#[test]
fn user_requests_precede_guest_then_connection_and_runtime() {
    use Connection::*;
    use RowStatus as S;
    let mut a = Activity {
        runtime: Runtime::Running,
        guest_waiting: true,
        pending_input: true,
        child_request: Some(ChildRequest::Approval),
        blocked_on_thread: true,
        ..Default::default()
    };
    assert_eq!(a.status(Offline), S::Approval);
    assert!(!a.working());
    a.child_request = None;
    assert_eq!(a.status(Offline), S::Input);
    a.pending_input = false;
    assert_eq!(a.status(Offline), S::Request);
    assert!(a.working());
    a.guest_waiting = false;
    for (phase, status) in [
        (Available, S::Offline),
        (Offline, S::Offline),
        (Unsupported, S::Offline),
        (Error, S::Offline),
        (Connecting, S::Connecting),
        (Reconnecting, S::Reconnecting),
        (Connected, S::Waiting),
    ] {
        assert_eq!(a.status(phase), status);
    }
    a.runtime = Runtime::Idle;
    assert_eq!(a.status(Offline), S::Waiting);
    a.background_holds_completion = true;
    assert_eq!(a.status(Offline), S::Offline);
    a.runtime = Runtime::Preparing;
    assert_eq!(a.status(Connected), S::Preparing);
    a.runtime = Runtime::Waiting;
    assert_eq!(a.status(Connected), S::Working);
}

#[test]
fn completion_dots_do_not_cover_requests_or_failures_or_force_settlement() {
    let saved = env("a");
    let latest = Run {
        status: Outcome::Failed,
        completed: Some(90),
        ..Default::default()
    };
    let mut a = Activity {
        runtime: Runtime::Failed,
        visited_at: Some(40),
        latest: Some(latest),
        ..Default::default()
    };
    let mut rows = [
        "failure",
        "done",
        "approval",
        "cancelled",
        "limit",
        "opened",
    ]
    .map(|id| row("a", id));
    rows[0].activity = a;
    a.runtime = Runtime::Inactive;
    a.latest = Some(Run {
        status: Outcome::Completed,
        ..latest
    });
    rows[1].activity = a;
    rows[2].activity = Activity {
        pending_approval: true,
        ..a
    };
    rows[3].activity = Activity {
        latest: Some(Run {
            status: Outcome::Cancelled,
            ..latest
        }),
        ..a
    };
    rows[4].activity = Activity {
        runtime: Runtime::Limited,
        visited_at: Some(100),
        ..rows[0].activity
    };
    rows[5].activity = Activity {
        visited_at: Some(100),
        ..rows[0].activity
    };
    let list = project(&[snapshot(&saved, &rows)], expanded(), 0, str::cmp).unwrap();
    assert_eq!(list.settled, 0);
    let read = |key: &str| {
        list.rows
            .iter()
            .find(|r| r.thread.key.thread() == key)
            .map(|r| (r.status, r.unread))
            .unwrap()
    };
    use RowStatus::*;
    assert_eq!(read("failure"), (Failed, false));
    assert_eq!(read("done"), (Ready, true));
    assert_eq!(read("approval"), (Approval, false));
    assert_eq!(read("cancelled"), (Ready, false));
    assert_eq!(read("limit"), (Limited, false));
    assert_eq!(read("opened"), (Ready, false));
}

#[test]
fn collapsed_shelves_keep_only_the_scoped_selection_not_the_same_local_id() {
    let east = env("east");
    let west = env("west");
    let mut pair = ["east", "west"].map(|id| row(id, "work"));
    for r in &mut pair {
        r.activity.runtime = Runtime::Running;
    }
    let filter = Filter {
        working_expanded: Some(false),
        selected: Some(&pair[1].key),
        ..Default::default()
    };
    let l = project(
        &[snapshot(&east, &pair[..1]), snapshot(&west, &pair[1..])],
        filter,
        0,
        str::cmp,
    )
    .unwrap();
    assert_eq!(l.working, 2);
    assert_eq!(l.rows.len(), 1);
    assert_eq!(l.rows[0].thread.key, pair[1].key);
}

#[test]
fn reserve_snoozed_before_settled_and_keep_locally_queued_rows_visible() {
    let saved = env("a");
    let asleep = Snooze {
        until: 200,
        since: Some(50),
        question_at: Some(48),
        runtime_approval: false,
        runtime_question: false,
        runtime_updated_at: None,
    };
    let mut rows = ["parked", "old", "new", "queued", "ended"].map(|id| row("a", id));
    rows[0].placement = Placement {
        snooze: Some(asleep),
        settled: true,
        pinned: true,
        ..Default::default()
    };
    rows[1].activity.pending_input = true;
    rows[1].placement.snooze = Some(asleep);
    rows[2].activity.pending_input = true;
    rows[2].placement.snooze = Some(Snooze {
        question_at: Some(51),
        ..asleep
    });
    rows[3].placement.settled = true;
    rows[3].placement.locally_queued = true;
    rows[3].activity.runtime = Runtime::Queued;
    rows[4].placement.settled = true;
    rows[4].placement.pinned = true;
    let snap = snapshot(&saved, &rows);
    let l = project(&[snap], expanded(), 100, str::cmp).unwrap();
    assert_eq!(ids(&l), ["new", "queued", "parked", "old", "ended"]);
    assert_eq!((l.working, l.snoozed, l.settled), (1, 2, 1));
    let awake = project(&[snap], expanded(), 200, str::cmp).unwrap();
    assert_eq!((awake.snoozed, awake.settled), (0, 2));
    let no = Snapshot {
        supports_settlement: false,
        supports_snooze: false,
        ..snap
    };
    let flat = project(&[no], expanded(), 100, str::cmp).unwrap();
    assert_eq!((flat.snoozed, flat.settled), (0, 0));
    assert_eq!(flat.rows[0].group, Group::Pinned);
}

#[test]
fn initial_ten_plus_selected_is_local_not_server_paging() {
    let saved = env("a");
    let rows: Vec<_> = (0..12)
        .map(|n| {
            let mut item = row("a", &format!("{n:02}"));
            item.placement.settled = true;
            item.placement.settled_at = Some(50 - n);
            item
        })
        .collect();
    let snap = snapshot(&saved, &rows);
    let filter = Filter {
        selected: Some(&rows[11].key),
        ..expanded()
    };
    let list = project(&[snap], filter, 0, str::cmp).unwrap();
    assert_eq!(
        (list.settled, list.hidden_settled, list.rows.len()),
        (12, 1, 11)
    );
    assert_eq!(list.rows.last().unwrap().thread.key, rows[11].key);
    let folded = project(
        &[snap],
        Filter {
            settled_expanded: false,
            ..filter
        },
        0,
        str::cmp,
    )
    .unwrap();
    assert_eq!(ids(&folded), ["11"]);
    assert_eq!(folded.hidden_settled, 1);
}

#[test]
fn timestamps_do_not_override_manual_tiers_and_working_uses_authored_time() {
    let saved = env("a");
    let mut rows =
        ["keyless", "pin", "moved", "back", "user", "old", "unknown"].map(|id| row("a", id));
    rows[0].placement.pinned = true;
    rows[0].placement.created = 100;
    rows[1].placement.pinned = true;
    rows[1].placement.pin_order = Some("z".into());
    rows[2].placement.active_order = Some("m".into());
    rows[2].placement.active_order_at = Some(50);
    rows[3].placement.active_order = Some("z".into());
    rows[3].placement.active_order_at = Some(50);
    rows[3].activity.latest = Some(Run {
        status: Outcome::Completed,
        completed: Some(51),
        ..Default::default()
    });
    for r in &mut rows[4..] {
        r.activity.runtime = Runtime::Running;
        r.activity.latest = Some(Run {
            requested: Some(90),
            ..Default::default()
        });
    }
    rows[4].placement.authored = LastAuthored::At(80);
    rows[6].placement.authored = LastAuthored::None;
    let l = project(&[snapshot(&saved, &rows)], expanded(), 0, str::cmp).unwrap();
    assert_eq!(
        ids(&l),
        ["pin", "keyless", "back", "moved", "old", "user", "unknown"]
    );
}

#[test]
fn settled_ties_use_plain_order_even_with_a_different_host_collation() {
    let saved = env("a");
    let mut rows = ["a", "b", "A", "B"].map(|id| row("a", id));
    rows[0].placement.settled = true;
    rows[3].placement.settled = true;
    let layout = project(&[snapshot(&saved, &rows)], expanded(), 0, |a, b| b.cmp(a)).unwrap();
    assert_eq!(ids(&layout), ["b", "A", "B", "a"]);
}
