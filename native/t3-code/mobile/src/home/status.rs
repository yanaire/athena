use crate::Connection;

/// Already decoded runtime summary. A usage-limit failure is distinct from an ordinary failure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Runtime {
    #[default]
    Inactive,
    Preparing,
    Queued,
    Starting,
    Running,
    Waiting,
    Idle,
    Failed,
    Limited,
}

impl Runtime {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Queued | Self::Starting | Self::Running | Self::Waiting
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    InFlight,
    Completed,
    Interrupted,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Run {
    pub status: Outcome,
    pub requested: Option<i64>,
    pub started: Option<i64>,
    pub completed: Option<i64>,
    /// True when this run is still the active runtime's run.
    pub current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildRequest {
    Approval,
    Input,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    Connecting,
    Reconnecting,
    Offline,
    Approval,
    Input,
    Request,
    Preparing,
    Working,
    Waiting,
    Failed,
    Limited,
    Ready,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Activity {
    pub runtime: Runtime,
    pub latest: Option<Run>,
    pub visited_at: Option<i64>,
    pub pending_approval: bool,
    pub pending_input: bool,
    pub child_request: Option<ChildRequest>,
    pub guest_waiting: bool,
    pub remote_working: bool,
    pub blocked_on_thread: bool,
    /// Awaited background task, background subagent or other completion-holding job.
    pub background_holds_completion: bool,
    /// Plan mode and a proposal the user can act on.
    pub actionable_plan: bool,
}

impl Activity {
    /// No previous visit does not count as an unread completion. Interruptions and
    /// cancellations do not count. Only Ready rows display the dot.
    pub fn unseen_completion(self) -> bool {
        let Some(run) = self.latest else {
            return false;
        };
        !matches!(run.status, Outcome::Interrupted | Outcome::Cancelled)
            && run
                .completed
                .zip(self.visited_at)
                .is_some_and(|(end, seen)| end > seen)
    }

    fn seen_failure(self) -> bool {
        self.latest
            .filter(|run| run.status == Outcome::Failed)
            .and_then(|run| run.completed.or(run.started).or(run.requested))
            .zip(self.visited_at)
            .is_some_and(|(at, seen)| at <= seen)
    }

    pub fn status(self, phase: Connection) -> RowStatus {
        use RowStatus::*;
        if self.pending_approval || self.child_request == Some(ChildRequest::Approval) {
            return Approval;
        }
        if self.pending_input || self.child_request == Some(ChildRequest::Input) {
            return Input;
        }
        if self.guest_waiting {
            return Request;
        }
        if self.runtime.active()
            || (self.runtime == Runtime::Idle && self.background_holds_completion)
        {
            match phase {
                Connection::Connected => {}
                Connection::Connecting => return Connecting,
                Connection::Reconnecting => return Reconnecting,
                _ => return Offline,
            }
        }
        match self.runtime {
            Runtime::Running if self.blocked_on_thread => Waiting,
            Runtime::Preparing => Preparing,
            Runtime::Running | Runtime::Queued | Runtime::Starting | Runtime::Waiting => Working,
            Runtime::Idle => Waiting,
            _ if self.remote_working => Working,
            Runtime::Limited => Limited,
            Runtime::Failed if !self.seen_failure() => Failed,
            _ => Ready,
        }
    }

    /// Shelf membership is not the status badge: e.g. a guest request can be
    /// visible on a working row, and a thread waiting for a tool remains busy.
    pub fn working(self) -> bool {
        if self.pending_approval || self.pending_input || self.child_request.is_some() {
            return false;
        }
        if self.remote_working {
            return true;
        }
        let finished = self
            .latest
            .is_some_and(|run| run.status != Outcome::InFlight && !run.current);
        (self.runtime.active() || self.runtime == Runtime::Idle)
            && !(self.actionable_plan && finished)
    }
}
