//! Each edition commits a complete study checkpoint. A dispatch whose intent
//! survived a crash may have performed external work. Only the process that
//! committed the intent can checkpoint its result. A reopened host can inspect
//! or cancel the dispatch, or recover it after operator approval.

use super::super::{unix_ms, Result};
use athena_core::{v040::SelectionContext, EngineError};
use athena_storage::{
    publication::{Publication, Receipt},
    DesktopStore,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Discovery,
    Review,
    Design,
    Baseline,
    Proposed,
    Verify,
    Report,
}

impl Stage {
    fn needs_tokens(self, attempt: u32) -> bool {
        matches!(self, Self::Discovery | Self::Review) || self == Self::Design && attempt == 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Running,
    Paused,
    Blocked,
    Cancelled,
    Completed,
}

#[derive(PartialEq, Eq)]
enum BlockDisposition {
    Uncertain,
    Settled,
    Declined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub seconds: u64,
    pub tokens: u64,
    pub experiments: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            seconds: 900,
            tokens: 30_000,
            experiments: 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub stage: Stage,
    pub attempt: u32,
    pub output: Value,
    pub artifacts: Vec<Receipt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Study {
    pub goal: String,
    pub model: String,
    pub provider: String,
    pub status: Status,
    pub tasks: Vec<Task>,
    pub active: Vec<Stage>,
    pub limits: Limits,
    pub tokens_used: u64,
    pub experiments_used: u32,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection: Option<SelectionContext>,
    schema: u8,
    project: String,
    session: String,
    deadline_unix_ms: u64,
    next: Stage,
    attempt: u32,
    #[serde(skip)]
    edition: u64,
    #[serde(skip)]
    dispatch_owned: bool,
    #[serde(skip)]
    monotonic_deadline: Option<Instant>,
}

impl Study {
    pub fn create(
        store: &DesktopStore,
        project: &str,
        session: &str,
        goal: &str,
        provider: &str,
        model: &str,
        limits: Limits,
    ) -> Result<Self> {
        Self::create_with_selection(store, project, session, goal, provider, model, limits, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_with_selection(
        store: &DesktopStore,
        project: &str,
        session: &str,
        goal: &str,
        provider: &str,
        model: &str,
        limits: Limits,
        selection: Option<SelectionContext>,
    ) -> Result<Self> {
        store.require_writable_session(project, session)?;
        if let Some(selection) = &selection {
            super::signal::validate_selection(project, selection)?;
        }
        let goal = goal.trim();
        if goal.is_empty()
            || goal.len() > 16_384
            || [provider, model].iter().any(|id| {
                id.is_empty()
                    || id.len() > 256
                    || id.trim() != *id
                    || id.chars().any(char::is_control)
            })
            || limits.seconds == 0
            || limits.tokens == 0
            || limits.experiments == 0
        {
            return Err(invalid(
                "Expected a goal, provider, model, and positive study limits.",
            ));
        }
        let now = unix_ms()?;
        let deadline_unix_ms = limits
            .seconds
            .checked_mul(1_000)
            .and_then(|duration| now.checked_add(duration))
            .ok_or_else(|| invalid("The study deadline is too large."))?;
        let mut study = Self {
            goal: goal.into(),
            provider: provider.into(),
            model: model.into(),
            status: Status::Ready,
            tasks: vec![],
            active: vec![],
            limits,
            tokens_used: 0,
            experiments_used: 0,
            reason: None,
            selection,
            schema: 1,
            project: project.into(),
            session: session.into(),
            deadline_unix_ms,
            next: Stage::Discovery,
            attempt: 1,
            edition: 0,
            dispatch_owned: false,
            monotonic_deadline: None,
        };
        study.attach_clock()?;
        study.edition = study.write(store, 0)?;
        Ok(study)
    }

    pub fn load(store: &DesktopStore, project: &str, session: &str) -> Result<Option<Self>> {
        store.require_visible_session(project, session)?;
        let Some((receipt, bytes)) =
            store.latest_publication(project, &publication_name(session))?
        else {
            return Ok(None);
        };
        let mut study: Self = serde_json::from_slice(&bytes)
            .map_err(|_| invalid("The study checkpoint is unreadable."))?;
        if study.schema != 1 || study.project != project || study.session != session {
            return Err(invalid(
                "The study checkpoint does not match this conversation.",
            ));
        }
        study.edition = receipt.version;
        study.attach_clock()?;
        Ok(Some(study))
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn selection(&self) -> Option<&SelectionContext> {
        self.selection.as_ref()
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn remaining_seconds(&self) -> u64 {
        let remaining = self.remaining_time();
        remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0)
    }

    pub fn remaining_time(&self) -> Duration {
        let absolute = Duration::from_millis(
            self.deadline_unix_ms
                .saturating_sub(unix_ms().unwrap_or(u64::MAX)),
        );
        self.monotonic_deadline.map_or(Duration::ZERO, |deadline| {
            absolute.min(deadline.saturating_duration_since(Instant::now()))
        })
    }

    pub fn remaining_tokens(&self) -> u64 {
        self.limits.tokens.saturating_sub(self.tokens_used)
    }

    /// A successful claim is the only authorization to execute this wave.
    /// Reserve both experiment dispatches before either child can start.
    pub fn start(&mut self, store: &DesktopStore) -> Result<Vec<Stage>> {
        if self.status != Status::Ready || !self.active.is_empty() {
            return Err(invalid("The study must be ready before dispatch."));
        }
        if let Some(reason) = self.limit_reason(self.next) {
            self.block(store, reason)?;
            return Ok(vec![]);
        }
        let mut next = self.clone();
        next.active = match self.next {
            Stage::Baseline => {
                next.experiments_used += 2;
                vec![Stage::Baseline, Stage::Proposed]
            }
            stage => vec![stage],
        };
        next.status = Status::Running;
        next.dispatch_owned = true;
        self.commit(store, next)?;
        Ok(self.active.clone())
    }

    /// Commit the entire wave or leave its intent and budget unchanged.
    pub fn finish(
        &mut self,
        store: &DesktopStore,
        mut outputs: Vec<Task>,
        tokens: u64,
        repeat: bool,
    ) -> Result<()> {
        if self.status != Status::Running || !self.dispatch_owned {
            return Err(invalid(
                "Only the host that claimed the current dispatch may checkpoint it.",
            ));
        }
        outputs.sort_by_key(|task| task.stage);
        if !outputs
            .iter()
            .map(|task| task.stage)
            .eq(self.active.iter().copied())
            || outputs.iter().any(|task| {
                task.attempt != self.attempt
                    || task
                        .artifacts
                        .iter()
                        .any(|artifact| artifact.project != self.project)
            })
            || repeat && self.next != Stage::Verify
        {
            return Err(invalid(
                "Outputs must match every task in the current dispatch and study attempt.",
            ));
        }
        let mut next = self.clone();
        next.tasks.extend(outputs);
        next.tokens_used = next.tokens_used.saturating_add(tokens);
        next.status = Status::Ready;
        next.active.clear();
        next.dispatch_owned = false;
        next.next = match self.next {
            Stage::Discovery => Stage::Review,
            Stage::Review => Stage::Design,
            Stage::Design => Stage::Baseline,
            Stage::Baseline => Stage::Verify,
            Stage::Verify if repeat && next.limit_reason(Stage::Baseline).is_none() => {
                next.attempt += 1;
                Stage::Design
            }
            Stage::Verify => Stage::Report,
            Stage::Report => {
                next.status = Status::Completed;
                Stage::Report
            }
            Stage::Proposed => {
                return Err(invalid("Proposed must be dispatched alongside Baseline."))
            }
        };
        if next.tokens_used > next.limits.tokens {
            next.status = Status::Blocked;
            next.reason = Some("Reported usage exceeded the study token limit.".into());
        }
        self.commit(store, next)
    }

    /// Retain the active intent whenever external effects are uncertain.
    pub fn block(&mut self, store: &DesktopStore, reason: &str) -> Result<()> {
        self.record_block(store, reason, 0, BlockDisposition::Uncertain)
    }

    /// Clear a claimed dispatch after proving its work is settled and retryable.
    pub fn block_idle(&mut self, store: &DesktopStore, reason: &str, tokens: u64) -> Result<()> {
        self.record_block(store, reason, tokens, BlockDisposition::Settled)
    }

    /// Release the reserved experiment budget after an operator decline before effects.
    pub(super) fn block_declined(
        &mut self,
        store: &DesktopStore,
        reason: &str,
        tokens: u64,
    ) -> Result<()> {
        if self.status != Status::Running || !self.dispatch_owned || self.active.is_empty() {
            return Err(invalid("Only a claimed dispatch can be declined."));
        }
        self.record_block(store, reason, tokens, BlockDisposition::Declined)
    }

    /// Keep the intent when effects are uncertain, while recording observed usage.
    pub(super) fn block_uncertain(
        &mut self,
        store: &DesktopStore,
        reason: &str,
        tokens: u64,
    ) -> Result<()> {
        self.record_block(store, reason, tokens, BlockDisposition::Uncertain)
    }

    fn record_block(
        &mut self,
        store: &DesktopStore,
        reason: &str,
        tokens: u64,
        disposition: BlockDisposition,
    ) -> Result<()> {
        let settled = disposition != BlockDisposition::Uncertain;
        if !matches!(self.status, Status::Running | Status::Ready)
            || (settled || tokens > 0) && !self.active.is_empty() && !self.dispatch_owned
        {
            return Err(invalid("Only a ready or claimed study can be blocked."));
        }
        let mut next = self.clone();
        next.status = Status::Blocked;
        next.reason = Some(reason.chars().take(2_048).collect());
        next.dispatch_owned = false;
        if settled {
            next.active.clear();
        }
        if disposition == BlockDisposition::Declined && self.next == Stage::Baseline {
            next.experiments_used = next
                .experiments_used
                .checked_sub(2)
                .ok_or_else(|| invalid("The claimed study has no experiment reservation."))?;
        }
        next.tokens_used = next.tokens_used.saturating_add(tokens);
        self.commit(store, next)
    }

    pub fn pause(&mut self, store: &DesktopStore) -> Result<()> {
        if self.status != Status::Ready || !self.active.is_empty() {
            return Err(invalid("The study can pause between dispatches."));
        }
        let mut next = self.clone();
        next.status = Status::Paused;
        self.commit(store, next)
    }

    pub fn resume(&mut self, store: &DesktopStore) -> Result<()> {
        if !matches!(self.status, Status::Paused | Status::Blocked) || !self.active.is_empty() {
            return Err(invalid("Only an idle paused or blocked study can resume."));
        }
        self.resume_next(store)
    }

    /// The host must hold the recovery lease and have explicit operator approval.
    pub fn resume_interrupted(&mut self, store: &DesktopStore) -> Result<()> {
        if self.dispatch_owned
            || self.active.is_empty()
            || !matches!(self.status, Status::Running | Status::Blocked)
        {
            return Err(invalid(
                "Only a reopened interrupted dispatch can be recovered.",
            ));
        }
        self.resume_next(store)
    }

    fn resume_next(&mut self, store: &DesktopStore) -> Result<()> {
        if let Some(reason) = self.limit_reason(self.next) {
            return Err(EngineError::new("study_limit", reason));
        }
        let mut next = self.clone();
        next.status = Status::Ready;
        next.reason = None;
        next.active.clear();
        self.commit(store, next)
    }

    pub fn cancel(&mut self, store: &DesktopStore) -> Result<()> {
        if matches!(self.status, Status::Completed | Status::Cancelled) {
            return Err(invalid("The study has already ended."));
        }
        let mut next = self.clone();
        next.status = Status::Cancelled;
        next.reason = Some(
            if self.active.is_empty() {
                "Cancelled."
            } else {
                "Cancelled with an unconfirmed dispatch outcome."
            }
            .into(),
        );
        next.active.clear();
        next.dispatch_owned = false;
        self.commit(store, next)
    }

    fn limit_reason(&self, stage: Stage) -> Option<&'static str> {
        if self.remaining_time().is_zero() {
            Some("The study reached its time limit.")
        } else if self.tokens_used > self.limits.tokens
            || stage.needs_tokens(self.attempt) && self.remaining_tokens() == 0
        {
            Some("The study reached its token limit.")
        } else if stage == Stage::Baseline
            && self
                .limits
                .experiments
                .saturating_sub(self.experiments_used)
                < 2
        {
            Some("The study cannot dispatch both experiments within its experiment limit.")
        } else {
            None
        }
    }

    fn attach_clock(&mut self) -> Result<()> {
        let remaining = self
            .deadline_unix_ms
            .saturating_sub(unix_ms()?)
            .min(self.limits.seconds.saturating_mul(1_000));
        self.monotonic_deadline = Some(
            Instant::now()
                .checked_add(Duration::from_millis(remaining))
                .ok_or_else(|| invalid("The study deadline is too large."))?,
        );
        Ok(())
    }

    fn commit(&mut self, store: &DesktopStore, mut next: Self) -> Result<()> {
        next.edition = next.write(store, self.edition)?;
        *self = next;
        Ok(())
    }

    fn write(&self, store: &DesktopStore, expected: u64) -> Result<u64> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| invalid("The study checkpoint cannot be encoded."))?;
        let name = publication_name(&self.session);
        let edition = Publication {
            name: &name,
            media_type: "application/json",
            bytes: &bytes,
        };
        let receipt = store
            .publish_if_latest(&self.project, edition, expected)?
            .ok_or_else(|| {
                if expected == 0 {
                    EngineError::new("study_exists", "This conversation already has a study.")
                } else {
                    EngineError::new(
                        "study_changed",
                        "The study changed. Reload its latest checkpoint.",
                    )
                }
            })?;
        Ok(receipt.version)
    }
}

fn publication_name(session: &str) -> String {
    format!("study-{:x}.json", Sha256::digest(session.as_bytes()))
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_study", message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, sync::Barrier, thread};

    const PROJECT: &str = "p";
    const SESSION: &str = "study/user-1";

    fn open(db: &Path) -> DesktopStore {
        DesktopStore::open(db, None).unwrap()
    }

    fn setup(db: &Path) -> DesktopStore {
        let store = open(db);
        store.create_project(PROJECT, "Research").unwrap();
        store.create_session(PROJECT, SESSION, "Study").unwrap();
        store
    }

    fn create(store: &DesktopStore, limits: Limits) -> Result<Study> {
        Study::create(
            store,
            PROJECT,
            SESSION,
            "Compare two methods",
            "local",
            "model",
            limits,
        )
    }

    fn load(store: &DesktopStore) -> Study {
        Study::load(store, PROJECT, SESSION).unwrap().unwrap()
    }

    fn outputs(study: &Study, stages: &[Stage]) -> Vec<Task> {
        stages
            .iter()
            .rev()
            .map(|&stage| Task {
                stage,
                attempt: study.attempt(),
                output: Value::Null,
                artifacts: vec![],
            })
            .collect()
    }

    fn wave(
        study: &mut Study,
        store: &DesktopStore,
        expected: &[Stage],
        tokens: u64,
        repeat: bool,
    ) {
        let stages = study.start(store).unwrap();
        assert_eq!(stages, expected);
        study
            .finish(store, outputs(study, &stages), tokens, repeat)
            .unwrap();
    }

    #[test]
    fn resumes_committed_waves_and_keeps_attempts_and_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("research/native.db");
        let store = setup(&db);
        let mut study = create(
            &store,
            Limits {
                tokens: 3,
                ..Limits::default()
            },
        )
        .unwrap();
        wave(&mut study, &store, &[Stage::Discovery], 1, false);
        study.pause(&store).unwrap();
        drop(study);
        drop(store);

        let store = open(&db);
        let mut study = load(&store);
        assert_eq!(study.status, Status::Paused);
        assert_eq!(study.tasks[0].stage, Stage::Discovery);
        assert_eq!(study.tokens_used, 1);
        study.resume(&store).unwrap();
        wave(&mut study, &store, &[Stage::Review], 1, false);
        wave(&mut study, &store, &[Stage::Design], 1, false);

        let stages = study.start(&store).unwrap();
        assert_eq!(stages, [Stage::Baseline, Stage::Proposed]);
        assert_eq!(load(&store).experiments_used, 2);
        assert!(study
            .finish(&store, outputs(&study, &stages[..1]), 0, false)
            .is_err());
        assert_eq!(load(&store).active, stages);
        study
            .finish(&store, outputs(&study, &stages), 0, false)
            .unwrap();
        assert_eq!(study.experiments_used, 2);

        wave(&mut study, &store, &[Stage::Verify], 0, true);
        assert_eq!(study.attempt(), 2);
        wave(&mut study, &store, &[Stage::Design], 0, false);
        wave(
            &mut study,
            &store,
            &[Stage::Baseline, Stage::Proposed],
            0,
            false,
        );
        wave(&mut study, &store, &[Stage::Verify], 0, true);
        wave(&mut study, &store, &[Stage::Report], 0, false);
        let study = load(&store);
        assert_eq!(study.status, Status::Completed);
        assert_eq!(study.tasks.len(), 11);
        assert_eq!(study.experiments_used, 4);
        assert_eq!(study.tokens_used, 3);
    }

    #[test]
    fn competing_hosts_cannot_claim_or_replay_an_unknown_dispatch() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("research/native.db");
        let store = setup(&db);
        let other = open(&db);
        let barrier = Barrier::new(2);
        let (first, second) = thread::scope(|scope| {
            let first = scope.spawn(|| {
                barrier.wait();
                create(&store, Limits::default())
            });
            let second = scope.spawn(|| {
                barrier.wait();
                create(&other, Limits::default())
            });
            (first.join().unwrap(), second.join().unwrap())
        });
        let mut owner = match (first, second) {
            (Ok(study), Err(error)) | (Err(error), Ok(study)) => {
                assert_eq!(error.code, "study_exists");
                study
            }
            results => panic!("Expected one successful creation: {results:?}"),
        };
        let mut stale = load(&other);
        let active = owner.start(&store).unwrap();
        assert_eq!(stale.start(&other).unwrap_err().code, "study_changed");
        assert_eq!(stale.status, Status::Ready);

        let mut recovered = load(&other);
        assert_eq!(recovered.status, Status::Running);
        assert_eq!(recovered.active, active);
        assert!(recovered.start(&other).is_err());
        assert!(recovered
            .finish(&other, outputs(&recovered, &active), 1, false)
            .is_err());
        assert!(recovered.block_idle(&other, "Unknown", 0).is_err());
        recovered.block(&other, "Unknown").unwrap();
        assert!(recovered.resume(&other).is_err());
        recovered.cancel(&other).unwrap();
        assert_eq!(
            owner
                .finish(&store, outputs(&owner, &active), 1, false)
                .unwrap_err()
                .code,
            "study_changed"
        );
        assert_eq!(load(&other).status, Status::Cancelled);
    }

    #[test]
    fn budget_blocks_before_dispatch_and_survives_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("research/native.db");
        let store = setup(&db);
        let mut study = create(
            &store,
            Limits {
                experiments: 1,
                ..Limits::default()
            },
        )
        .unwrap();
        wave(&mut study, &store, &[Stage::Discovery], 1, false);
        wave(&mut study, &store, &[Stage::Review], 1, false);
        wave(&mut study, &store, &[Stage::Design], 1, false);
        assert!(study.start(&store).unwrap().is_empty());
        let mut study = load(&store);
        assert_eq!(study.status, Status::Blocked);
        assert_eq!(study.experiments_used, 0);
        assert!(study.active.is_empty());
        assert_eq!(study.resume(&store).unwrap_err().code, "study_limit");
    }

    #[test]
    fn interrupted_recovery_retains_charges_and_checks_budget_and_edition() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(&tmp.path().join("research/native.db"));
        let mut owner = create(&store, Limits::default()).unwrap();
        for stage in [Stage::Discovery, Stage::Review, Stage::Design] {
            wave(&mut owner, &store, &[stage], 1, false);
        }
        let deadline = owner.deadline_unix_ms;
        let stages = owner.start(&store).unwrap();
        assert!(owner.resume_interrupted(&store).is_err());
        owner.block_uncertain(&store, "Interrupted", 1).unwrap();
        let mut recovered = load(&store);
        let mut stale = load(&store);
        assert!(recovered.resume(&store).is_err());
        recovered.resume_interrupted(&store).unwrap();
        assert_eq!(recovered.status, Status::Ready);
        assert!(recovered.active.is_empty());
        assert_eq!(recovered.deadline_unix_ms, deadline);
        assert_eq!(recovered.tokens_used, 4);
        assert_eq!(recovered.experiments_used, 2);
        assert_eq!(
            stale.resume_interrupted(&store).unwrap_err().code,
            "study_changed"
        );
        assert_eq!(recovered.start(&store).unwrap(), stages);
        let mut exhausted = load(&store);
        assert_eq!(exhausted.experiments_used, 4);
        assert_eq!(
            exhausted.resume_interrupted(&store).unwrap_err().code,
            "study_limit"
        );
        assert_eq!(exhausted.active, stages);
    }

    #[test]
    fn declined_experiment_releases_only_its_reservation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(&tmp.path().join("research/native.db"));
        let mut study = create(&store, Limits::default()).unwrap();
        for stage in [Stage::Discovery, Stage::Review, Stage::Design] {
            wave(&mut study, &store, &[stage], 1, false);
        }
        study.start(&store).unwrap();
        assert_eq!(study.experiments_used, 2);
        assert!(load(&store).block_declined(&store, "Declined", 0).is_err());
        study.block_declined(&store, "Declined", 0).unwrap();
        let mut study = load(&store);
        assert_eq!(study.status, Status::Blocked);
        assert!(study.active.is_empty());
        assert_eq!(study.experiments_used, 0);
        assert_eq!(study.tokens_used, 3);
        study.resume(&store).unwrap();
        assert_eq!(
            study.start(&store).unwrap(),
            [Stage::Baseline, Stage::Proposed]
        );
        assert_eq!(study.experiments_used, 2);
    }

    #[test]
    fn restores_the_original_deadline_and_charges_settled_failures_once() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("research/native.db");
        let store = setup(&db);
        let mut study = create(&store, Limits::default()).unwrap();
        let deadline = study.deadline_unix_ms;
        study.start(&store).unwrap();
        study
            .block_idle(&store, "Invalid model response", 25)
            .unwrap();
        assert!(study
            .block_idle(&store, "Invalid model response", 25)
            .is_err());

        let mut study = load(&store);
        assert_eq!(study.deadline_unix_ms, deadline);
        assert_eq!(study.tokens_used, 25);
        assert!(study.active.is_empty());
        let mut expired = study.clone();
        expired.deadline_unix_ms = unix_ms().unwrap();
        study.commit(&store, expired).unwrap();
        let mut study = load(&store);
        assert_eq!(study.remaining_seconds(), 0);
        assert_eq!(study.resume(&store).unwrap_err().code, "study_limit");
        assert_eq!(load(&store).tokens_used, 25);
    }
}
