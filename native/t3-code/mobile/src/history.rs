//! Top-of-thread "Load earlier" control. The host supplies already authorized rows and
//! performs any transport, projection and rendering. This module never loads a page.
mod order;
pub use order::Slot;

use crate::{
    MobileState, Route, ThreadKey, Visit,
    timeline::{Audience, Reader, Scoped},
};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Ready,
    Loading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    ReadFailed,
    DidNotAdvance,
    InvalidPage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Control {
    pub button: Option<Button>,
    pub notice: Option<Notice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    Busy,
    Stale,
    Foreign,
    Invalid,
    DidNotAdvance,
}

/// A fresh top-level snapshot. A cursor is opaque and never interpreted as a URL.
pub struct Head<'a> {
    pub key: &'a ThreadKey,
    pub cursor: Option<&'a str>,
    pub more: bool,
    pub failed: bool,
}

/// A steer includes a queued message promoted to steer.
#[derive(Clone, Copy)]
pub enum Kind {
    User { human: bool, steer: bool },
    Notification,
    Other,
}

impl Kind {
    fn stops(self) -> bool {
        matches!(
            self,
            Self::Notification | Self::User { human: true, .. } | Self::User { steer: false, .. }
        )
    }
}

#[derive(Clone, Copy)]
pub struct Row<'a> {
    pub id: &'a str,
    pub kind: Kind,
    /// The host must exclude rolled-back and hidden items using its latest projection.
    pub eligible: bool,
}

/// Only contiguous pages of this thread's own rows. No hidden body or command payload.
pub struct Page<'a> {
    pub key: &'a ThreadKey,
    pub items: &'a [Scoped<'a, Row<'a>>],
    /// Number of UTF-16 code units in JSON.stringify(page.items), not UTF-8 bytes.
    pub serialized_units: usize,
    pub more: bool,
    pub earlier_user: bool,
    pub next: Option<&'a str>,
    pub detached: bool,
}

#[derive(Default)]
struct Progress {
    pages: usize,
    items: usize,
    units: usize,
    seen: HashSet<String>,
}

impl Progress {
    // These are continuation limits, not a reason to discard a valid page already received.
    fn keep_paging(&mut self, page: &Page<'_>) -> bool {
        if !page.more
            || page.detached
            || (!page.earlier_user && page.items.iter().any(|r| r.value.kind.stops()))
        {
            return false;
        }
        self.pages += 1;
        self.items = self.items.saturating_add(page.items.len());
        self.units = self.units.saturating_add(page.serialized_units);
        self.pages < 16 && self.items < 4000 && self.units < 8 * 1_048_576
    }
}

/// One attempt, not just the cursor. Even a retry with identical text gets a new ticket.
#[derive(Clone)]
pub struct Request(Arc<str>);

impl Request {
    pub fn cursor(&self) -> &str {
        &self.0
    }
}

/// Apply the accepted order to the exact supplied slices before handling any follow-up.
/// An optional follow-up is a decision for the same click, not a dispatched operation.
pub struct Applied {
    pub order: Vec<Slot>,
    pub follow_up: Option<Request>,
}

#[derive(Default)]
pub(super) struct State {
    cursor: Option<String>,
    active: Option<(Request, Progress)>,
    notice: Option<Notice>,
}

pub struct History<'a> {
    key: &'a ThreadKey,
    state: &'a mut State,
}

impl MobileState {
    /// The state belongs to one visible reader binding. Rebinding or leaving drops it.
    pub fn history(&mut self, reader: &Visit<Reader>) -> Option<History<'_>> {
        let Route::Thread(current, _, Audience::Visible(Some(binding))) = &mut self.route else {
            return None;
        };
        binding.reader.is_same_visit(reader).then(|| History {
            key: current.key(),
            state: &mut binding.earlier,
        })
    }
}

impl History<'_> {
    /// Call only when the host replaces the authoritative snapshot, not on every render.
    pub fn replace(&mut self, head: Head<'_>) -> Result<(), Error> {
        if head.key != self.key {
            return Err(Error::Foreign);
        }
        *self.state = State::default();
        if head.more {
            let Some(cursor) = head.cursor.filter(|s| !s.trim().is_empty()) else {
                self.state.notice = Some(Notice::DidNotAdvance);
                return Err(Error::DidNotAdvance);
            };
            self.state.cursor = Some(cursor.to_owned());
        }
        self.state.notice = head.failed.then_some(Notice::ReadFailed);
        Ok(())
    }

    pub fn control(&self) -> Control {
        let button = self.state.cursor.as_ref().map(|_| {
            if self.state.active.is_some() {
                Button::Loading
            } else {
                Button::Ready
            }
        });
        Control {
            button,
            notice: self.state.notice,
        }
    }

    /// Explicit press only. No automatic initial read, scroll event or network effect.
    pub fn begin(&mut self) -> Result<Request, Error> {
        if self.state.active.is_some() {
            return Err(Error::Busy);
        }
        self.issue(Progress::default())
    }

    fn issue(&mut self, mut progress: Progress) -> Result<Request, Error> {
        let cursor = self.state.cursor.as_deref().ok_or(Error::Unavailable)?;
        progress.seen.insert(cursor.to_owned());
        let request = Request(Arc::from(cursor));
        self.state.active = Some((request.clone(), progress));
        self.state.notice = None;
        Ok(request)
    }

    fn take(&mut self, request: &Request) -> Result<Progress, Error> {
        self.state
            .active
            .take_if(|(active, _)| Arc::ptr_eq(&active.0, &request.0))
            .map(|(_, progress)| progress)
            .ok_or(Error::Stale)
    }

    /// A failed read unlocks the same button and never issues a retry.
    pub fn failed(&mut self, request: &Request) -> Result<(), Error> {
        self.take(request)?;
        self.state.notice = Some(Notice::ReadFailed);
        Ok(())
    }

    /// Responses outside this visit or superseded by a snapshot cannot advance the cursor.
    pub fn apply(
        &mut self,
        request: &Request,
        current: &[Scoped<'_, &str>],
        page: Page<'_>,
    ) -> Result<Applied, Error> {
        let mut progress = self.take(request)?;
        self.state.notice = Some(Notice::InvalidPage);
        if page.key != self.key
            || current.iter().any(|r| r.key != self.key)
            || page.items.iter().any(|r| r.key != self.key)
        {
            return Err(Error::Foreign);
        }
        if page.detached || page.serialized_units < 2 {
            return Err(Error::Invalid);
        }
        let next = if page.more {
            let Some(cursor) = page
                .next
                .filter(|s| !s.trim().is_empty() && !progress.seen.contains(*s))
            else {
                self.state.notice = Some(Notice::DidNotAdvance);
                return Err(Error::DidNotAdvance);
            };
            Some(cursor.to_owned())
        } else {
            None
        };
        let order = order::interleave(current, page.items)?;
        self.state.cursor = next;
        self.state.notice = None;
        let follow_up = progress
            .keep_paging(&page)
            .then(|| self.issue(progress))
            .transpose()?;
        Ok(Applied { order, follow_up })
    }
}
