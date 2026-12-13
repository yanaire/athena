use std::time::Duration;

use crate::Environment;

const FAILED_ATTEMPT_GRACE: Duration = Duration::from_secs(1);
const MIN_VISIBLE: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadKey {
    environment: String,
    thread: String,
}

impl ThreadKey {
    pub fn new(environment: &str, thread: &str) -> Option<Self> {
        if environment.is_empty() || thread.is_empty() {
            return None;
        }
        Some(Self {
            environment: environment.into(),
            thread: thread.into(),
        })
    }

    pub fn environment(&self) -> &str {
        &self.environment
    }
    pub fn thread(&self) -> &str {
        &self.thread
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Available,
    Offline,
    Connecting,
    Reconnecting,
    Connected,
    Error,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Empty,
    Cached,
    Synchronizing,
    Live,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Empty,
    Cached,
    Synchronizing,
    Live,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Explicit,
    WorkspaceRestore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Missing,
    SwitchedOff,
    UnknownEnvironment,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadView {
    Opening,
    Chat,
    ConnectionWait {
        retrying: bool,
    },
    Unavailable(Unavailable),
    /// Navigation intent only. The host must still check focus and visit at dispatch time.
    ReplaceWithDraft,
    /// Navigation intent, not deletion of thread or cache.
    CloseReopened,
}

/// The runtime snapshot may precede the saved settings catalog during startup.
#[derive(Clone, Copy, Debug)]
pub struct Readiness {
    pub loading_connections: bool,
    pub registered: bool,
    pub cache_read: bool,
    pub connection: Connection,
    pub shell: Shell,
    pub shell_error: bool,
    pub detail: Detail,
    /// Stable for the same observation; a new error gets a new ID even with identical text.
    pub detail_error: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Selection<'a> {
    pub key: &'a ThreadKey,
    pub archived_or_deleted: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    pub key: &'a ThreadKey,
    pub environment: Option<&'a Environment>,
    pub read: Readiness,
    pub selected: Option<Selection<'a>>,
    pub listed: bool,
    pub removed_by_shell: bool,
    pub focused: bool,
    pub has_inspector: bool,
}

impl Frame<'_> {
    pub(super) fn matches(&self, key: &ThreadKey) -> bool {
        self.key == key
            && self
                .environment
                .is_none_or(|env| env.id == key.environment())
            && self.selected.is_none_or(|row| row.key == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    Connecting,
    Unreachable,
}

impl Readiness {
    fn current_error(self, before_connected: Option<u64>) -> bool {
        self.detail_error.is_some()
            && !(self.connection == Connection::Connected && self.detail_error == before_connected)
    }

    fn hydrating(self, detail_error: bool) -> bool {
        if self.detail == Detail::Deleted || self.shell_error || detail_error {
            return false;
        }
        if self.loading_connections {
            return true;
        }
        if !self.registered {
            return false;
        }
        if !self.cache_read {
            return true;
        }
        match self.connection {
            Connection::Available
            | Connection::Offline
            | Connection::Reconnecting
            | Connection::Error => false,
            Connection::Connecting => true,
            Connection::Connected | Connection::Unsupported => {
                self.shell == Shell::Synchronizing
                    || self.detail == Detail::Synchronizing
                    || (self.connection == Connection::Connected
                        && (self.shell == Shell::Empty || self.detail == Detail::Empty))
            }
        }
    }

    fn attempt(self, enabled: bool) -> Option<Attempt> {
        if !self.registered || !enabled || self.detail == Detail::Deleted {
            return None;
        }
        match self.connection {
            Connection::Available | Connection::Connecting => Some(Attempt::Connecting),
            Connection::Offline | Connection::Reconnecting | Connection::Error => {
                Some(Attempt::Unreachable)
            }
            Connection::Connected | Connection::Unsupported => None,
        }
    }

    fn reason(self, enabled: bool) -> Unavailable {
        if !self.registered {
            Unavailable::UnknownEnvironment
        } else if !enabled {
            Unavailable::SwitchedOff
        } else if self.connection == Connection::Unsupported {
            Unavailable::Unsupported
        } else {
            Unavailable::Missing
        }
    }

    /// An unproven restored conversation may have stale cached detail. Do not close
    /// over another page, or discard that detail while a fresh read is still coming.
    fn reopening(
        self,
        alone: bool,
        removed: bool,
        gone: Option<bool>,
        detail_error: bool,
    ) -> Option<ThreadView> {
        if !alone {
            return None;
        }
        if removed {
            return Some(ThreadView::CloseReopened);
        }
        if !gone.unwrap_or(self.detail == Detail::Deleted) {
            return None;
        }
        let synced = gone.is_none() || self.detail == Detail::Live;
        let sync_coming = !detail_error
            && (self.loading_connections
                || (self.registered
                    && matches!(
                        self.connection,
                        Connection::Connecting | Connection::Connected
                    )));
        Some(if !synced && sync_coming {
            ThreadView::Opening
        } else {
            ThreadView::CloseReopened
        })
    }

    fn redirect_to_draft(self, shown: bool) -> bool {
        shown && self.detail == Detail::Deleted
    }
}

// The delayed status is independent of whether a cached thread is being shown.
// A restored row can hide it immediately without losing the minimum visibility window.
#[derive(Default)]
enum Failure {
    #[default]
    Idle,
    Pending(Duration),
    Shown(Duration),
}

impl Failure {
    fn update(&mut self, now: Duration, failed: bool) -> bool {
        *self = match *self {
            Self::Idle if failed => Self::Pending(now.saturating_add(FAILED_ATTEMPT_GRACE)),
            Self::Pending(at) if failed && now >= at => {
                Self::Shown(now.saturating_add(MIN_VISIBLE))
            }
            Self::Pending(at) if failed => Self::Pending(at),
            Self::Shown(until) if failed || now < until => Self::Shown(until),
            _ => Self::Idle,
        };
        matches!(self, Self::Shown(_))
    }
}

pub(super) struct Conversation {
    pub(super) view: ThreadView,
    unproven: bool,
    shown: bool,
    waited: bool,
    failure: Failure,
    observed: Duration,
    pub(super) deadline: Option<Duration>,
    error_before_connected: Option<u64>,
}

impl Conversation {
    pub(super) fn new(origin: Origin) -> Self {
        Self {
            view: ThreadView::Opening,
            unproven: origin == Origin::WorkspaceRestore,
            shown: false,
            waited: false,
            failure: Failure::Idle,
            observed: Duration::ZERO,
            deadline: None,
            error_before_connected: None,
        }
    }

    pub(super) fn observe(&mut self, now: Duration, frame: &Frame<'_>) -> bool {
        if now < self.observed {
            return false;
        }
        self.observed = now;
        let read = frame.read;
        if read.connection != Connection::Connected {
            self.error_before_connected = read.detail_error;
        }
        self.shown |= frame.selected.is_some();
        if frame.listed && read.shell == Shell::Live {
            self.unproven = false;
        }

        // A local read or quick reconnect can resolve a failed attempt before it is visible.
        let enabled = frame.environment.map(|env| env.enabled);
        let attempt = if frame.selected.is_some() {
            self.waited = false;
            None
        } else {
            read.attempt(enabled == Some(true))
        };
        let failed = attempt == Some(Attempt::Unreachable);
        let visible = self.failure.update(now, failed);
        self.waited |= failed && visible;
        self.deadline = match self.failure {
            Failure::Pending(at) if !self.waited => Some(at),
            Failure::Shown(until) if !failed => Some(until),
            _ => None,
        };

        let detail_error = read.current_error(self.error_before_connected);
        self.view = if self.unproven
            && let Some(view) = read.reopening(
                frame.focused && !frame.has_inspector,
                frame.removed_by_shell,
                frame.selected.map(|row| row.archived_or_deleted),
                detail_error,
            ) {
            view
        } else if frame.selected.is_some() {
            ThreadView::Chat
        } else if let Some(attempt) = attempt
            && self.waited
        {
            ThreadView::ConnectionWait {
                retrying: attempt == Attempt::Connecting,
            }
        } else if attempt.is_some() || read.hydrating(detail_error) {
            ThreadView::Opening
        } else if read.redirect_to_draft(self.shown) {
            if frame.focused {
                ThreadView::ReplaceWithDraft
            } else {
                ThreadView::Opening
            }
        } else {
            ThreadView::Unavailable(read.reason(enabled.unwrap_or(true)))
        };
        true
    }
}
