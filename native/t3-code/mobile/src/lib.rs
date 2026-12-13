//! Native mobile navigation state. No renderer, transport, timers or storage are started here.
#![forbid(unsafe_code)]

mod environment;
pub mod history;
pub mod home;
mod launch;
pub mod observed;
mod thread;
pub mod timeline;

pub use environment::{Environment, Sections, Source, sections};
pub use launch::RowHold;
pub use thread::{
    Connection, Detail, Frame, Origin, Readiness, Selection, Shell, ThreadKey, ThreadView,
    Unavailable,
};

use launch::Launch;
use std::{sync::Arc, time::Duration};
use thread::Conversation;

/// The identity fields of a normalized new-task route, not its title or message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftKey {
    pub request: Option<String>,
    pub draft: Option<String>,
    pub environment: Option<String>,
    pub project: Option<String>,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub incoming_share: Option<String>,
}

/// An in-memory ticket for exactly one visit, even when returning to the same key.
#[derive(Clone, Debug)]
pub struct Visit<K>(Arc<K>);

impl<K> Visit<K> {
    pub fn key(&self) -> &K {
        self.0.as_ref()
    }

    fn is_same_visit(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Default)]
enum Route {
    #[default]
    Home,
    Connections,
    Draft(Visit<DraftKey>),
    Thread(Visit<ThreadKey>, Conversation, timeline::Audience),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Scene<'a> {
    Splash,
    Home,
    Connections,
    Draft(&'a DraftKey),
    Thread(&'a ThreadKey, ThreadView),
}

/// One authenticated application lifetime. Discard on account change.
#[derive(Default)]
pub struct MobileState {
    launch: Launch,
    route: Route,
}

impl MobileState {
    pub fn scene(&self) -> Scene<'_> {
        if !self.launch.hidden {
            return Scene::Splash;
        }
        match &self.route {
            Route::Home => Scene::Home,
            Route::Connections => Scene::Connections,
            Route::Draft(visit) => Scene::Draft(visit.key()),
            Route::Thread(visit, conversation, _) => Scene::Thread(visit.key(), conversation.view),
        }
    }

    pub fn hold_home_rows(&self) -> Option<RowHold> {
        self.launch.hold()
    }

    /// Home finished laying out its initial list. No later list may postpone this launch.
    pub fn settle_home_rows(&mut self) {
        self.launch.settle();
    }

    /// Call after registering layout holds. Returns true only on the transition to visible.
    pub fn try_hide_splash(
        &mut self,
        elapsed: Duration,
        preferences_ready: bool,
        catalog: Option<&[Environment]>,
    ) -> bool {
        self.launch.try_hide(elapsed, preferences_ready, catalog)
    }

    pub fn home(&mut self) {
        self.route = Route::Home;
    }

    pub fn connections(&mut self) {
        self.launch.settle();
        self.route = Route::Connections;
    }

    pub fn draft(&mut self, key: DraftKey) -> Visit<DraftKey> {
        self.launch.settle();
        let visit = Visit(Arc::new(key));
        self.route = Route::Draft(visit.clone());
        visit
    }

    /// Consume a submission acknowledgment in place. This never submits a message.
    pub fn submitted(
        &mut self,
        from: &Visit<DraftKey>,
        key: ThreadKey,
    ) -> Option<Visit<ThreadKey>> {
        let Route::Draft(current) = &self.route else {
            return None;
        };
        if !current.is_same_visit(from)
            || from
                .key()
                .environment
                .as_ref()
                .is_some_and(|id| id != key.environment())
        {
            return None;
        }
        Some(self.open_thread(key, Origin::Explicit))
    }

    pub fn open_thread(&mut self, key: ThreadKey, origin: Origin) -> Visit<ThreadKey> {
        self.launch.settle();
        let visit = Visit(Arc::new(key));
        self.route = Route::Thread(
            visit.clone(),
            Conversation::new(origin),
            timeline::Audience::Hidden,
        );
        visit
    }

    /// Next monotonic time at which the host should re-observe the latest snapshot.
    pub fn thread_deadline(&self) -> Option<Duration> {
        match &self.route {
            Route::Thread(_, state, _) => state.deadline,
            _ => None,
        }
    }

    /// Apply a complete observation from this visit, not a delta. Reject stale or foreign data.
    /// The host re-evaluates with monotonic time at the one-second failed-connection deadline.
    pub fn observe(&mut self, visit: &Visit<ThreadKey>, now: Duration, frame: &Frame<'_>) -> bool {
        let Route::Thread(current, state, reader) = &mut self.route else {
            return false;
        };
        if !current.is_same_visit(visit) || !frame.matches(current.key()) {
            return false;
        }
        if !state.observe(now, frame) {
            return false;
        }
        reader.observe(frame.focused && state.view == ThreadView::Chat);
        true
    }
}
