//! Projection of an authorized foreground conversation. No outbox, links, tool payloads,
//! transport, approval commands or retry actions live here.
mod message;
mod pending;
pub use message::{Body, Bubble, Creator, Message, Role, Sender};
pub use pending::{Activity, Delivery, LocalMessage, LocalRead, Phase, Receipt};

use crate::{MobileState, Route, ThreadKey, ThreadView, Visit};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// A host observation, not a grant. A guest never inherits this application's transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    Operator,
    Observer,
    Guest,
}

pub(super) enum Audience {
    Hidden,
    Visible(Option<Binding>),
}

pub(super) struct Binding {
    pub reader: Visit<Reader>,
    pub earlier: Box<crate::history::State>,
}

impl Audience {
    pub(super) fn observe(&mut self, visible: bool) {
        if !visible {
            *self = Self::Hidden;
        } else if matches!(self, Self::Hidden) {
            *self = Self::Visible(None);
        }
    }
}

#[derive(Clone, Copy)]
pub struct Scoped<'a, T> {
    pub key: &'a ThreadKey,
    pub value: T,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Notices {
    pub pending_approvals: usize,
    pub pending_input: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preparation {
    None,
    Worktree,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Failed,
    Interrupted,
    Other,
}

#[derive(Clone, Copy)]
pub struct Run<'a> {
    pub id: &'a str,
    pub state: RunState,
    pub started: bool,
    pub preparation: Preparation,
}

/// Normalized evidence from an eligible turn item. Ordinary errors or chat strings
/// never become a setup retry by mentioning the same words.
#[derive(Clone, Copy)]
pub enum Evidence<'a> {
    FailedError { code: &'a str },
    InterruptedCommand { label: &'a str },
    Other,
}

impl Run<'_> {
    fn retryable(self, evidence: Evidence<'_>) -> bool {
        match (self.state, evidence) {
            (
                RunState::Failed,
                Evidence::FailedError {
                    code: "workspace_preparation_failed",
                },
            ) => self.preparation != Preparation::None,
            (
                RunState::Interrupted,
                Evidence::InterruptedCommand {
                    label: "Preparing workspace",
                },
            ) => !self.started && self.preparation == Preparation::Worktree,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Entry<'a> {
    Message(Message<'a>),
    Preparation {
        run_id: Option<&'a str>,
        evidence: Evidence<'a>,
    },
    /// A divider, work group, workflow opener or other separately rendered item.
    Boundary,
}

#[derive(Clone, Copy)]
pub struct Suggestion<'a> {
    pub pending: bool,
    pub guest_name: Option<&'a str>,
    pub words: &'a str,
}

/// A full read, not an incremental feed. Every row must refer to the same visit's thread.
/// Suggestions are already in submission order, and only belong in an operator read.
pub struct Snapshot<'a> {
    pub key: &'a ThreadKey,
    pub entries: &'a [Scoped<'a, Entry<'a>>],
    pub runs: &'a [Scoped<'a, Run<'a>>],
    pub notices: Option<Scoped<'a, Notices>>,
    pub suggestions: &'a [Scoped<'a, Suggestion<'a>>],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line<'a> {
    Bubble(Bubble<'a>),
    Compaction,
    WorkspacePreparation {
        retryable: bool,
    },
    PendingTurn {
        phase: Phase,
        fold: bool,
    },
    GuestPending {
        name: Option<&'a str>,
        words: &'a str,
    },
}

pub struct Feed<'a> {
    pub lines: Vec<Line<'a>>,
    pub notices: Notices,
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedError {
    StaleVisit,
    WrongThread,
    AmbiguousId,
    PrivateSuggestions,
    PrivatePending,
}

impl<'a> Feed<'a> {
    fn push_message(
        &mut self,
        message: Message<'a>,
        delivery: Option<Delivery>,
        previous_user: &mut bool,
    ) {
        if delivery.is_none() && message.is_compaction() {
            *previous_user = false;
            self.lines.push(Line::Compaction);
            return;
        }
        let Some(mut bubble) = message.present() else {
            return;
        };
        bubble.delivery = delivery;
        let own = bubble.role == Role::User;
        if own
            && *previous_user
            && let Some(Line::Bubble(previous)) = self.lines.last_mut()
        {
            previous.grouped_with_next = true;
            bubble.grouped_with_previous = true;
            bubble.continues_steer = previous.steer && bubble.steer;
        }
        *previous_user = own;
        self.lines.push(Line::Bubble(bubble));
    }
}

impl MobileState {
    /// Rebind on every visibility or audience change. Old asynchronous reads become invalid
    /// even on an Operator -> Guest -> Operator round trip on the same thread.
    pub fn bind_timeline(
        &mut self,
        visit: &Visit<ThreadKey>,
        reader: Reader,
    ) -> Option<Visit<Reader>> {
        let Route::Thread(current, state, Audience::Visible(bound)) = &mut self.route else {
            return None;
        };
        if !current.is_same_visit(visit) {
            return None;
        }
        *bound = (self.launch.hidden && state.view == ThreadView::Chat && reader != Reader::Guest)
            .then(|| Binding {
                reader: Visit(Arc::new(reader)),
                earlier: Box::default(),
            });
        bound.as_ref().map(|slot| slot.reader.clone())
    }

    /// The result borrows both the current route and its host-provided text. No message
    /// body, request, proposal or preparation event is retained in navigation state.
    pub fn timeline<'a>(
        &'a self,
        reader: &Visit<Reader>,
        snapshot: Snapshot<'a>,
    ) -> Result<Feed<'a>, FeedError> {
        self.project_timeline(reader, snapshot, None)
    }

    /// Merge local operator-only presentation state. This never enqueues, prunes or sends.
    pub fn pending_timeline<'a>(
        &'a self,
        reader: &Visit<Reader>,
        snapshot: Snapshot<'a>,
        local: LocalRead<'a>,
    ) -> Result<Feed<'a>, FeedError> {
        self.project_timeline(reader, snapshot, Some(local))
    }

    fn project_timeline<'a>(
        &'a self,
        reader: &Visit<Reader>,
        snapshot: Snapshot<'a>,
        local: Option<LocalRead<'a>>,
    ) -> Result<Feed<'a>, FeedError> {
        let Route::Thread(current, state, Audience::Visible(bound)) = &self.route else {
            return Err(FeedError::StaleVisit);
        };
        if state.view != ThreadView::Chat
            || !bound
                .as_ref()
                .is_some_and(|r| r.reader.is_same_visit(reader))
        {
            return Err(FeedError::StaleVisit);
        }
        if current.key() != snapshot.key
            || snapshot.entries.iter().any(|e| e.key != snapshot.key)
            || snapshot.runs.iter().any(|e| e.key != snapshot.key)
            || snapshot.notices.is_some_and(|e| e.key != snapshot.key)
            || snapshot.suggestions.iter().any(|e| e.key != snapshot.key)
        {
            return Err(FeedError::WrongThread);
        }
        let read_only = *reader.key() != Reader::Operator;
        if read_only && !snapshot.suggestions.is_empty() {
            return Err(FeedError::PrivateSuggestions);
        }
        if read_only && local.is_some() {
            return Err(FeedError::PrivatePending);
        }
        let mut runs = HashMap::new();
        for run in snapshot.runs {
            if run.value.id.is_empty() || runs.insert(run.value.id, run.value).is_some() {
                return Err(FeedError::AmbiguousId);
            }
        }
        let mut feed = Feed {
            lines: Vec::new(),
            notices: snapshot.notices.map(|n| n.value).unwrap_or_default(),
            read_only,
        };
        let mut ids = HashSet::new();
        for entry in snapshot.entries {
            if let Entry::Message(message) = entry.value
                && (message.id.is_empty() || !ids.insert(message.id))
            {
                return Err(FeedError::AmbiguousId);
            }
        }
        let pending = local
            .map(|l| l.plan(snapshot.key, &ids))
            .transpose()?
            .unwrap_or_default();
        let mut previous_user = false;
        for entry in snapshot.entries {
            match entry.value {
                Entry::Boundary => previous_user = false,
                Entry::Preparation { run_id, evidence } => {
                    let retryable = run_id
                        .and_then(|id| runs.get(id))
                        .is_some_and(|r| r.retryable(evidence));
                    feed.lines.push(Line::WorkspacePreparation { retryable });
                    previous_user = false;
                }
                Entry::Message(mut message) => {
                    let mut delivery = None;
                    if let Some(anchor) = pending.anchor.filter(|m| m.id == message.id) {
                        if !matches!(
                            message.sender,
                            Sender::User {
                                creator: Creator::Human,
                                ..
                            }
                        ) || message.content != anchor.content
                        {
                            return Err(FeedError::AmbiguousId);
                        }
                        message.attachments |= anchor.attachments;
                        delivery = Some(Delivery::Creation);
                    }
                    feed.push_message(message, delivery, &mut previous_user);
                }
            }
        }
        for (message, delivery) in pending.append {
            feed.push_message(message, Some(delivery), &mut previous_user);
        }
        if let Some((phase, fold)) = pending.turn {
            feed.lines.push(Line::PendingTurn { phase, fold });
        }
        feed.lines.extend(
            snapshot
                .suggestions
                .iter()
                .map(|row| row.value)
                .filter(|row| row.pending)
                .map(|row| Line::GuestPending {
                    name: row.guest_name,
                    words: row.words,
                }),
        );
        Ok(feed)
    }
}
