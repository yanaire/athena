//! Merge host-provided pending rows for presentation only. No outbox or local file access.
use super::{Body, Creator, FeedError, Message, Scoped, Sender};
use crate::ThreadKey;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The normal trailing fold takes the place of the small Pending label.
    Queued {
        show_label: bool,
    },
    Acknowledged,
    Creation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Sending,
    Starting,
}

/// The host detects a thinking row or a fold that still has a working timestamp.
/// A closed fold is idle. This is not an assertion about provider execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Thinking,
    WorkingFold,
}

/// Only the presentable parts of a direct, local user input.
#[derive(Clone, Copy)]
pub struct LocalMessage<'a> {
    pub id: &'a str,
    pub content: Body<'a>,
    pub attachments: bool,
}

impl<'a> LocalMessage<'a> {
    fn direct(self) -> Message<'a> {
        Message {
            id: self.id,
            sender: Sender::User {
                creator: Creator::Human,
                steer: false,
            },
            content: self.content,
            attachments: self.attachments,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Receipt<'a> {
    pub message: LocalMessage<'a>,
    /// Older servers acknowledge without returning a commit sequence.
    pub sequence: Option<u64>,
}

/// An operator-only read. The selected thread's creation is separate from its normal queue.
/// The receipt list may cover other conversations in this account. All other inputs are scoped.
pub struct LocalRead<'a> {
    pub key: &'a ThreadKey,
    pub sequence: u64,
    /// From projection.messages, even if a rollback removed the turn from the visible feed.
    pub projected_ids: &'a [Scoped<'a, &'a str>],
    /// Message IDs still in the complete feed but now hidden by folding or presentation.
    pub hidden_feed_ids: &'a [Scoped<'a, &'a str>],
    pub queued: &'a [Scoped<'a, LocalMessage<'a>>],
    pub acknowledged: &'a [Scoped<'a, Receipt<'a>>],
    pub creation: Option<Scoped<'a, LocalMessage<'a>>>,
    pub activity: Activity,
    pub zen: bool,
}

impl<'a> LocalRead<'a> {
    pub fn empty(key: &'a ThreadKey) -> Self {
        Self {
            key,
            sequence: 0,
            projected_ids: &[],
            hidden_feed_ids: &[],
            queued: &[],
            acknowledged: &[],
            creation: None,
            activity: Activity::Idle,
            zen: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Plan<'a> {
    pub anchor: Option<LocalMessage<'a>>,
    pub append: Vec<(Message<'a>, Delivery)>,
    pub turn: Option<(Phase, bool)>,
}

impl<'a> LocalRead<'a> {
    pub(super) fn plan(
        self,
        key: &ThreadKey,
        visible: &HashSet<&str>,
    ) -> Result<Plan<'a>, FeedError> {
        if self.key != key
            || self.queued.iter().any(|r| r.key != key)
            || self.creation.is_some_and(|r| r.key != key)
            || self
                .projected_ids
                .iter()
                .chain(self.hidden_feed_ids)
                .any(|r| r.key != key)
        {
            return Err(FeedError::WrongThread);
        }
        let projected: HashSet<_> = self.projected_ids.iter().map(|r| r.value).collect();
        let hidden: HashSet<_> = self.hidden_feed_ids.iter().map(|r| r.value).collect();
        if projected.contains("") || hidden.contains("") {
            return Err(FeedError::AmbiguousId);
        }
        let delivered = |id: &str| visible.contains(id) || hidden.contains(id);
        let mut queued = HashSet::new();
        for row in self.queued {
            if row.value.id.is_empty() || !queued.insert(row.value.id) {
                return Err(FeedError::AmbiguousId);
            }
        }

        let mut result = Plan::default();
        let creation = self.creation.map(|r| r.value);
        if creation.is_some_and(|m| m.id.is_empty() || queued.contains(m.id)) {
            return Err(FeedError::AmbiguousId);
        }

        // A successful receipt can precede the first projection. Do not resurrect a
        // queued copy, a hidden row, or a committed row paged outside a bounded snapshot.
        let mut seen = HashSet::new();
        for row in self.acknowledged.iter().filter(|r| r.key == key) {
            let receipt = row.value;
            let id = receipt.message.id;
            if id.is_empty() || !seen.insert(id) {
                return Err(FeedError::AmbiguousId);
            }
            if queued.contains(id)
                || creation.is_some_and(|m| m.id == id)
                || receipt.sequence.is_some_and(|seq| self.sequence >= seq)
                || projected.contains(id)
                || delivered(id)
            {
                continue;
            }
            result
                .append
                .push((receipt.message.direct(), Delivery::Acknowledged));
        }
        // The host normally anchors the synthetic first prompt at its timestamp before
        // folding. Keep its attachment indicator without adding a second copy.
        if let Some(m) = creation.filter(|m| !projected.contains(m.id)) {
            if visible.contains(m.id) {
                result.anchor = Some(m);
            } else if !hidden.contains(m.id) {
                result.append.push((m.direct(), Delivery::Creation));
            }
        }
        for row in self.queued.iter().filter(|r| !delivered(r.value.id)) {
            result
                .append
                .push((row.value.direct(), Delivery::Queued { show_label: true }));
        }
        if let Some((last, kind)) = result.append.last_mut()
            && self.activity == Activity::Idle
            // Pending attachments are metadata on the local row, not projected attachments.
            && !last.has_compaction_text()
        {
            let phase = match kind {
                Delivery::Creation => return Ok(result),
                Delivery::Acknowledged => Phase::Starting,
                Delivery::Queued { show_label } => {
                    *show_label = self.zen;
                    Phase::Sending
                }
            };
            result.turn = Some((phase, !self.zen));
        }
        Ok(result)
    }
}
