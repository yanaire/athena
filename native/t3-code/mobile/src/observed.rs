//! Join two already authorized, live reads for the currently selected direct thread.
//! No wire parser, cache, request, permission grant or message body lives here.

use crate::{
    Connection, Detail, Environment, Frame, MobileState, Readiness, Scene, Selection, Shell,
    Source, ThreadKey, ThreadView, Visit, timeline::Reader,
};
use std::{sync::Arc, time::Duration};

/// Host identity for a single account / connection / permission lifetime.
/// Replace on every change, even when the environment or account name stays the same.
/// This marker is not a credential and must never be obtained from a response.
#[derive(Default)]
pub struct Generation(Arc<()>);

/// Independent host observations at dispatch and delivery. Only supply an audience
/// after rechecking the existing read permission. Times share one monotonic clock.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub generation: &'a Generation,
    pub environment: &'a Environment,
    pub project: &'a str,
    /// None unless this live read was authorized independently of the response.
    pub audience: Option<Reader>,
    pub expires_at: Duration,
    pub registered: bool,
    pub connection: Connection,
    /// The runtime cache, independent of the catalog cache used for launch.
    pub thread_cache_read: bool,
    /// Focused, with no inspector or other covering surface.
    pub foreground: bool,
}

impl Context<'_> {
    fn accepts(self, key: &ThreadKey, now: Duration) -> bool {
        self.registered
            && self.connection == Connection::Connected
            && self.foreground
            && self.thread_cache_read
            && self.environment.enabled
            && self.environment.source == Source::Direct
            && self.environment.id == key.environment()
            && self.audience == Some(Reader::Observer)
            && now < self.expires_at
            && [self.project, key.environment(), key.thread()]
                .iter()
                .all(|id| !id.is_empty() && id.trim() == *id)
    }
}

/// Translate each field independently: explicit JSON null is Some(false),
/// a timestamp is Some(true), missing / unrecognized is None. Never default to live.
#[derive(Clone, Copy, Default)]
pub struct Marks {
    pub archived: Option<bool>,
    pub deleted: Option<bool>,
}

impl Marks {
    fn active(self) -> bool {
        self.archived == Some(false) && self.deleted == Some(false)
    }
}

#[derive(Clone, Copy)]
pub struct ProjectRow<'a> {
    pub id: &'a str,
    pub marks: Marks,
}

#[derive(Clone, Copy)]
pub struct ThreadRow<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub marks: Marks,
}

impl ThreadRow<'_> {
    fn selected(self, key: &ThreadKey, project: &str) -> bool {
        self.id == key.thread() && self.project_id == project && self.marks.active()
    }
}

/// Only an ordinary, already scoped active list, not an archive or partial update.
pub struct ShellRows<'a> {
    pub schema_version: Option<u8>,
    pub projects: &'a [ProjectRow<'a>],
    pub threads: &'a [ThreadRow<'a>],
}

impl ShellRows<'_> {
    fn lists(&self, key: &ThreadKey, project: &str) -> bool {
        let mut projects = self.projects.iter().filter(|row| row.id == project);
        let mut threads = self.threads.iter().filter(|row| row.id == key.thread());
        self.schema_version == Some(2)
            && projects.next().is_some_and(|row| row.marks.active())
            && projects.next().is_none()
            && threads.next().is_some_and(|row| row.selected(key, project))
            && threads.next().is_none()
    }
}

/// Capture a clone for each callback before starting the pair. Never put a
/// newer ticket on an old result, even when IDs and revisions compare equal.
#[derive(Clone)]
pub struct Ticket(Arc<()>);

/// The ticket comes from the host callback, not the server. Preserve each
/// response's own snapshotSequence; never substitute the other response's value.
pub struct Reply<'a, T> {
    pub ticket: &'a Ticket,
    pub sequence: Option<i64>,
    pub value: T,
}

struct Pending {
    ticket: Ticket,
    generation: Arc<()>,
    visit: Visit<ThreadKey>,
    project: String,
    started: Duration,
    expires_at: Duration,
}

/// Keep a single pair per foreground route. Cancel on loss of focus, revocation,
/// coverage or a source change. No background work is started.
#[derive(Default)]
pub struct Pair(Option<Pending>);

impl Pair {
    /// This drops an outstanding pair only. The host must also invalidate any
    /// existing display binding and cached frame when its source changes.
    pub fn cancel(&mut self) {
        self.0 = None;
    }

    pub fn begin(
        &mut self,
        visit: &Visit<ThreadKey>,
        now: Duration,
        host: Context<'_>,
    ) -> Option<Ticket> {
        self.cancel();
        if !host.accepts(visit.key(), now) {
            return None;
        }
        let ticket = Ticket(Arc::new(()));
        self.0 = Some(Pending {
            ticket: ticket.clone(),
            generation: host.generation.0.clone(),
            visit: visit.clone(),
            project: host.project.into(),
            started: now,
            expires_at: host.expires_at,
        });
        Some(ticket)
    }

    /// Open only a still-pending visit. Never refresh or rebind a live chat.
    /// An incomplete or mismatched read does not imply deletion. No timeline is bound.
    pub fn observe(
        &mut self,
        app: &mut MobileState,
        now: Duration,
        host: Context<'_>,
        shell: Reply<'_, ShellRows<'_>>,
        detail: Reply<'_, ThreadRow<'_>>,
    ) -> Option<Reader> {
        let active = self.0.as_ref()?;
        if !Arc::ptr_eq(&active.generation, &host.generation.0)
            || !host.accepts(active.visit.key(), now)
            || host.project != active.project
            || host.expires_at != active.expires_at
            || now < active.started
        {
            self.cancel();
            return None;
        }
        // A late callback cannot consume the current pair.
        if ![shell.ticket, detail.ticket]
            .iter()
            .all(|ticket| Arc::ptr_eq(&ticket.0, &active.ticket.0))
        {
            return None;
        }
        let read = self.0.take()?;
        let key = read.visit.key();
        if !matches!(app.scene(), Scene::Thread(current, ThreadView::Opening) if current == key)
            || shell.sequence? < 0
            || shell.sequence != detail.sequence
            || !detail.value.selected(key, host.project)
            || !shell.value.lists(key, host.project)
        {
            return None;
        }
        let frame = Frame {
            key,
            environment: Some(host.environment),
            read: Readiness {
                loading_connections: false,
                registered: host.registered,
                cache_read: host.thread_cache_read,
                connection: host.connection,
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
        };
        app.observe(&read.visit, now, &frame)
            .then_some(Reader::Observer)
    }
}
