//! Read-only projection of the Home list, from already loaded shell rows.
//! Times are normalized integer Unix milliseconds. This never fetches more rows.
mod status;

use crate::{Connection, Environment, Shell, ThreadKey};
pub use status::{Activity, ChildRequest, Outcome, RowStatus, Run, Runtime};
use std::{
    borrow::Cow,
    cmp::{Ordering, Reverse},
    collections::HashSet,
};

const INITIAL_SETTLED: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lineage {
    #[default]
    Listed,
    Fork,
    Subagent,
    SideChat,
    WorkflowStep,
    /// Only when this client lists the parent. Orphaned delegates remain listed.
    UnderListedParent,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum LastAuthored {
    /// Old shells lack this field. An explicit null must not fall back to a run timestamp.
    #[default]
    Unreported,
    None,
    At(i64),
}

#[derive(Clone, Copy, Debug)]
pub struct Snooze {
    pub until: i64,
    pub since: Option<i64>,
    pub question_at: Option<i64>,
    pub runtime_question: bool,
    pub runtime_approval: bool,
    pub runtime_updated_at: Option<i64>,
}

impl Snooze {
    fn active(self, activity: Activity, now: i64) -> bool {
        if self.until <= now
            || self.runtime_approval
            || activity.pending_approval
            || activity.child_request.is_some()
            || activity.guest_waiting
        {
            return false;
        }
        if (activity.pending_input || self.runtime_question)
            && !self
                .since
                .zip(self.question_at)
                .is_some_and(|(start, asked)| asked <= start)
        {
            return false;
        }
        if matches!(activity.runtime, Runtime::Failed | Runtime::Limited) {
            let failed = match activity.latest {
                Some(run) if run.status == Outcome::Failed => run.completed,
                _ => self.runtime_updated_at,
            };
            return self
                .since
                .is_some_and(|start| failed.is_none_or(|at| at <= start));
        }
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct Placement {
    pub created: i64,
    pub updated: i64,
    pub unsettled_at: Option<i64>,
    pub latest_user_at: Option<i64>,
    pub authored: LastAuthored,
    pub pinned: bool,
    pub pin_order: Option<String>,
    pub active_order: Option<String>,
    pub active_order_at: Option<i64>,
    pub snooze: Option<Snooze>,
    /// Explicit settlement is not equivalent to a completed run.
    pub settled: bool,
    pub settled_at: Option<i64>,
    pub locally_queued: bool,
}

#[derive(Clone, Debug)]
pub struct HomeThread {
    pub key: ThreadKey,
    pub title: String,
    pub project: String,
    pub lineage: Lineage,
    pub archived: bool,
    /// Present only on the source of a departed conversation.
    pub continues_as: Option<ThreadKey>,
    pub activity: Activity,
    pub placement: Placement,
}

#[derive(Clone, Copy, Debug)]
pub struct Snapshot<'a> {
    pub environment: &'a Environment,
    pub shell: Shell,
    pub connection: Connection,
    pub supports_settlement: bool,
    pub supports_snooze: bool,
    pub threads: &'a [HomeThread],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Filter<'a> {
    pub environment: Option<&'a str>,
    /// Each pair is (environment, project), never just a project ID.
    pub projects: Option<&'a [(&'a str, &'a str)]>,
    pub selected: Option<&'a ThreadKey>,
    /// None disables the Working section. Some(false) collapses it.
    pub working_expanded: Option<bool>,
    pub snoozed_expanded: bool,
    pub settled_expanded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Pinned,
    Active,
    Working,
    Snoozed,
    Settled,
}

#[derive(Debug)]
pub struct Row<'a> {
    pub thread: &'a HomeThread,
    pub source: Shell,
    pub group: Group,
    pub status: RowStatus,
    pub unread: bool,
}

#[derive(Debug, Default)]
pub struct Layout<'a> {
    pub rows: Vec<Row<'a>>,
    pub working: usize,
    pub snoozed: usize,
    pub settled: usize,
    /// Already loaded but outside the initial window. No server count is inferred.
    pub hidden_settled: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidSnapshot {
    DuplicateEnvironment,
    DuplicateThread,
    WrongEnvironment,
}

// The active order space has a leading tier, ten inverted base-26 digits and a midpoint suffix.
fn implied_order(ms: i64) -> String {
    const MAX: i64 = 26_i64.pow(10) - 1;
    let mut value = MAX - ms.clamp(0, MAX);
    let mut key = *b"0aaaaaaaaaan";
    for digit in key[1..11].iter_mut().rev() {
        *digit += (value % 26) as u8;
        value /= 26;
    }
    String::from_utf8(key.into()).expect("ASCII order key")
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Rank<'a> {
    Pin(&'a str),
    LegacyPin(Reverse<i64>),
    Active(Cow<'a, str>),
    Working(Reverse<i64>),
    Snoozed(i64),
    Settled(Reverse<i64>),
}

impl HomeThread {
    fn active_key(&self, working_enabled: bool) -> Cow<'_, str> {
        let p = &self.placement;
        let created = p.created.max(p.unsettled_at.unwrap_or(0));
        let key = p.active_order.as_deref();
        if !working_enabled {
            return key.map_or_else(|| Cow::Owned(implied_order(created)), Cow::Borrowed);
        }
        let run = self.activity.latest.unwrap_or_default();
        let returned = created
            .max(run.requested.unwrap_or(0))
            .max(run.completed.unwrap_or(0));
        // An inbox move predating a new return no longer sets the order.
        if let (Some(saved), Some(at)) = (key, p.active_order_at)
            && returned <= at
        {
            let ceiling = implied_order(at.saturating_add(60_000));
            if saved >= ceiling.as_str() {
                return Cow::Borrowed(saved);
            }
            return Cow::Owned(ceiling);
        }
        Cow::Owned(implied_order(returned))
    }

    fn rank(&self, snapshot: &Snapshot<'_>, working_enabled: bool, now: i64) -> (Group, Rank<'_>) {
        let p = &self.placement;
        let run = self.activity.latest.unwrap_or_default();
        if snapshot.supports_snooze
            && let Some(s) = p.snooze
            && s.active(self.activity, now)
        {
            return (Group::Snoozed, Rank::Snoozed(s.until));
        }
        if snapshot.supports_settlement && p.settled && !p.locally_queued {
            let date = p
                .settled_at
                .or_else(|| {
                    [p.latest_user_at, run.requested, run.started, run.completed]
                        .into_iter()
                        .flatten()
                        .max()
                })
                .unwrap_or(p.updated);
            return (Group::Settled, Rank::Settled(Reverse(date)));
        }
        if p.pinned {
            return (
                Group::Pinned,
                match p.pin_order.as_deref() {
                    Some(key) => Rank::Pin(key),
                    None => Rank::LegacyPin(Reverse(p.created)),
                },
            );
        }
        if working_enabled && self.activity.working() {
            let sent = match p.authored {
                LastAuthored::Unreported => run.requested.unwrap_or(0),
                LastAuthored::None => 0,
                LastAuthored::At(at) => at,
            };
            return (Group::Working, Rank::Working(Reverse(p.created.max(sent))));
        }
        (
            Group::Active,
            Rank::Active(self.active_key(working_enabled)),
        )
    }
}

/// Projects only the current, authorized shell snapshot of each environment.
/// The host supplies locale-aware ID comparison for tied pins, active and working rows.
/// Settled rows instead use plain UTF-16 order to match the server's paging boundary.
pub fn project<'a>(
    snapshots: &[Snapshot<'a>],
    filter: Filter<'_>,
    now: i64,
    compare_ids: impl Fn(&str, &str) -> Ordering,
) -> Result<Layout<'a>, InvalidSnapshot> {
    let projects = filter
        .projects
        .map(|refs| refs.iter().copied().collect::<HashSet<_>>());
    let mut envs = HashSet::new();
    let mut listed = HashSet::new();
    let mut candidates = Vec::new();
    for snapshot in snapshots {
        let env = snapshot.environment;
        if !env.enabled
            || snapshot.shell == Shell::Empty
            || filter.environment.is_some_and(|id| id != env.id)
        {
            continue;
        }
        if !envs.insert(env.id.as_str()) {
            return Err(InvalidSnapshot::DuplicateEnvironment);
        }
        for thread in snapshot.threads {
            if thread.key.environment() != env.id {
                return Err(InvalidSnapshot::WrongEnvironment);
            }
            if thread.archived
                || !matches!(thread.lineage, Lineage::Listed | Lineage::Fork)
                || projects.as_ref().is_some_and(|pairs| {
                    !pairs.contains(&(env.id.as_str(), thread.project.as_str()))
                })
            {
                continue;
            }
            if !listed.insert(&thread.key) {
                return Err(InvalidSnapshot::DuplicateThread);
            }
            candidates.push((snapshot, thread));
        }
    }
    let working_enabled = filter.working_expanded.is_some();
    let mut ranked = Vec::with_capacity(candidates.len());
    for (snapshot, thread) in candidates {
        // Hiding a source before filtering its destination could hide both rows.
        if thread
            .continues_as
            .as_ref()
            .is_some_and(|to| listed.contains(to))
        {
            continue;
        }
        let (group, rank) = thread.rank(snapshot, working_enabled, now);
        let status = thread.activity.status(snapshot.connection);
        let row = Row {
            thread,
            source: snapshot.shell,
            group,
            status,
            unread: status == RowStatus::Ready && thread.activity.unseen_completion(),
        };
        ranked.push((rank, row));
    }
    ranked.sort_by(|(left, a), (right, b)| {
        left.cmp(right).then_with(|| {
            let x = &a.thread.key;
            let y = &b.thread.key;
            match a.group {
                Group::Snoozed => Ordering::Equal,
                Group::Settled => x.thread().encode_utf16().cmp(y.thread().encode_utf16()),
                _ => compare_ids(x.thread(), y.thread())
                    .then_with(|| compare_ids(x.environment(), y.environment())),
            }
        })
    });
    let mut list = Layout::default();
    for (_, row) in ranked {
        let selected = filter.selected == Some(&row.thread.key);
        let include = match row.group {
            Group::Pinned | Group::Active => true,
            Group::Working => {
                list.working += 1;
                filter.working_expanded == Some(true)
            }
            Group::Snoozed => {
                list.snoozed += 1;
                filter.snoozed_expanded
            }
            Group::Settled => {
                list.settled += 1;
                let in_initial = list.settled <= INITIAL_SETTLED;
                if !selected && !in_initial {
                    list.hidden_settled += 1;
                }
                filter.settled_expanded && in_initial
            }
        };
        if selected || include {
            list.rows.push(row);
        }
    }
    Ok(list)
}
