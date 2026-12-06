//! Bounded native research missions. A checkpoint is a completed iteration
//! boundary (or terminal partial iteration). Paused time counts toward the
//! original wall-clock deadline. Budget units count isolated role attempts.
pub mod adaptive;
mod dag;
pub mod dataset;
pub mod events;
mod journal;
mod live;
mod measurement;
pub mod model_routing;
pub mod plan;
mod rc;
mod routing;
pub mod study;
pub mod tool_discovery;
pub mod verification;

pub use dag::*;
pub use journal::*;
pub use live::{DurableMission, MissionScope};
pub use rc::{Evaluation, EvaluationMetric, Range, RcBounds, RcCutoffTool, RcParameters};
pub use routing::{Endpoint, ProviderRouter, ResearchRole, RoleBinding};

use athena_core::EngineError;
use athena_runtime::CancellationToken;
use routing::{Assignment, Reply};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

type Result<T> = std::result::Result<T, EngineError>;
fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_research", message)
}
fn digest(value: &impl Serialize) -> Result<String> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| invalid("Cannot encode research receipt."))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ResearchTool {
    RcCutoff,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StoppingCriteria {
    pub absolute_tolerance_hz: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutonomousMissionSpec {
    pub objective: String,
    pub bounds: RcBounds,
    pub metric: EvaluationMetric,
    pub allowed_tools: BTreeSet<ResearchTool>,
    pub roles: BTreeMap<ResearchRole, RoleBinding>,
    pub max_iterations: u32,
    /// One unit per dispatched role attempt, including failed or cancelled attempts.
    pub budget_limit: u64,
    pub time_limit_ms: u64,
    pub stopping: StoppingCriteria,
}

impl AutonomousMissionSpec {
    pub fn rc_low_pass(target_hz: f64, absolute_tolerance_hz: f64, bounds: RcBounds) -> Self {
        Self {
            objective: format!("Tune the RC low-pass cutoff to {target_hz} Hz."),
            bounds,
            metric: EvaluationMetric::RcCutoff { target_hz },
            allowed_tools: [ResearchTool::RcCutoff].into(),
            roles: ResearchRole::ALL
                .into_iter()
                .map(|role| {
                    (
                        role,
                        RoleBinding {
                            primary: Endpoint::local_rc(),
                            fallback: None,
                        },
                    )
                })
                .collect(),
            max_iterations: 10,
            budget_limit: 60,
            time_limit_ms: 60_000,
            stopping: StoppingCriteria {
                absolute_tolerance_hz,
            },
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.bounds.validate(self.metric)?;
        if self.objective.trim().is_empty()
            || self.max_iterations == 0
            || self.budget_limit == 0
            || self.time_limit_ms == 0
            || !self.stopping.absolute_tolerance_hz.is_finite()
            || self.stopping.absolute_tolerance_hz < 0.0
        {
            return Err(invalid(
                "Expected an objective, positive limits and a finite nonnegative tolerance.",
            ));
        }
        if !self.allowed_tools.contains(&ResearchTool::RcCutoff) {
            return Err(EngineError::new(
                "tool_denied",
                "RC cutoff evaluation requires the RC cutoff tool.",
            ));
        }
        for role in ResearchRole::ALL {
            if role == ResearchRole::Moonshot && !self.roles.contains_key(&role) {
                continue;
            }
            let route = self
                .roles
                .get(&role)
                .ok_or_else(|| invalid("Missing role binding."))?;
            if !route.primary.valid()
                || route
                    .fallback
                    .as_ref()
                    .is_some_and(|e| !e.valid() || e == &route.primary)
            {
                return Err(invalid("Invalid primary or fallback endpoint."));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SteeringDirective {
    Pause { note: String },
    Resume { note: String },
    NarrowBounds { bounds: RcBounds, note: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopReason {
    ToleranceMet,
    IterationLimit,
    BudgetLimit,
    TimeLimit,
    Cancelled,
    Failed,
    Interrupted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunStatus {
    Running,
    Paused,
    Stopped(StopReason),
}

#[derive(Debug, Serialize, Deserialize)]
struct State {
    spec: AutonomousMissionSpec,
    bounds: RcBounds,
    deadline_unix_ms: u64,
    iterations_completed: u32,
    units_spent: u64,
    status: RunStatus,
    board: ResearchBlackboard,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint<T> {
    version: u32,
    sha256: String,
    state: T,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResearchResult {
    pub reason: StopReason,
    pub iterations_completed: u32,
    pub units_spent: u64,
    pub winner: Option<Winner>,
    pub spec_sha256: String,
    pub journal_sha256: String,
    pub sha256: String,
}

pub struct ResearchEngine {
    state: State,
    cancel: CancellationToken,
    deadline: Instant,
}

fn unix_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| d.as_millis().try_into().ok())
        .ok_or_else(|| invalid("System clock is unavailable."))
}

#[derive(Clone, Copy)]
enum Task {
    Plan,
    Propose {
        role: ResearchRole,
        hypothesis: usize,
    },
    Evaluate {
        candidate: usize,
    },
    Verify {
        evaluation: usize,
    },
}

impl ResearchEngine {
    pub fn new(spec: AutonomousMissionSpec, parent: &CancellationToken) -> Result<Self> {
        spec.validate()?;
        let board = ResearchBlackboard::new(digest(&spec)?);
        let deadline_unix_ms = unix_ms()?
            .checked_add(spec.time_limit_ms)
            .ok_or_else(|| invalid("Deadline overflow."))?;
        let state = State {
            board,
            deadline_unix_ms,
            bounds: spec.bounds,
            spec,
            iterations_completed: 0,
            units_spent: 0,
            status: RunStatus::Running,
        };
        Self::attach(state, parent)
    }

    fn attach(state: State, parent: &CancellationToken) -> Result<Self> {
        let remaining = state
            .deadline_unix_ms
            .saturating_sub(unix_ms()?)
            .min(state.spec.time_limit_ms);
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(remaining))
            .ok_or_else(|| invalid("Deadline overflow."))?;
        let mut engine = Self {
            state,
            cancel: parent.child_token(),
            deadline,
        };
        engine.observe_limits();
        Ok(engine)
    }

    pub fn spec(&self) -> &AutonomousMissionSpec {
        &self.state.spec
    }
    pub fn blackboard(&self) -> &ResearchBlackboard {
        &self.state.board
    }
    pub fn active_bounds(&self) -> RcBounds {
        self.state.bounds
    }
    pub fn iterations_completed(&self) -> u32 {
        self.state.iterations_completed
    }
    pub fn units_spent(&self) -> u64 {
        self.state.units_spent
    }
    pub fn status(&self) -> RunStatus {
        if matches!(self.state.status, RunStatus::Stopped(_)) {
            return self.state.status;
        }
        if self.cancel.is_cancelled() {
            return RunStatus::Stopped(StopReason::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return RunStatus::Stopped(StopReason::TimeLimit);
        }
        self.state.status
    }
    fn observe_limits(&mut self) {
        self.state.status = self.status();
    }
    pub fn best(&self) -> Result<Option<Winner>> {
        self.state.board.winner(self.state.bounds)
    }

    pub fn steer(&mut self, directive: SteeringDirective) -> Result<()> {
        self.observe_limits();
        let mut bounds = self.state.bounds;
        let (status, note) = match (&directive, self.status()) {
            (SteeringDirective::Pause { note }, RunStatus::Running) => (RunStatus::Paused, note),
            (SteeringDirective::Resume { note }, RunStatus::Paused) => (RunStatus::Running, note),
            (
                SteeringDirective::NarrowBounds { bounds: next, note },
                status @ (RunStatus::Paused | RunStatus::Running),
            ) => {
                next.validate(self.spec().metric)?;
                if !bounds.encloses(*next) {
                    return Err(invalid("Steering may only narrow current bounds."));
                }
                bounds = *next;
                (status, note)
            }
            _ => {
                return Err(invalid(
                    "Directive is unavailable in the current mission state.",
                ))
            }
        };
        if note.trim().is_empty() {
            return Err(invalid("Provide a steering note."));
        }
        self.state.board.append(
            self.state.iterations_completed,
            JournalEvent::Steering(directive),
        )?;
        self.state.bounds = bounds;
        self.state.status = status;
        Ok(())
    }

    /// Store these bytes atomically in the caller's chosen persistence layer.
    pub fn checkpoint(&mut self) -> Result<Vec<u8>> {
        self.observe_limits();
        serde_json::to_vec(&Checkpoint {
            version: 1,
            sha256: digest(&self.state)?,
            state: &self.state,
        })
        .map_err(|_| invalid("Cannot encode checkpoint."))
    }

    pub fn restore(bytes: &[u8], parent: &CancellationToken) -> Result<Self> {
        let saved: Checkpoint<State> =
            serde_json::from_slice(bytes).map_err(|_| invalid("Malformed checkpoint."))?;
        if saved.version != 1 || saved.sha256 != digest(&saved.state)? {
            return Err(invalid("Invalid checkpoint version or digest."));
        }
        let state = saved.state;
        state.spec.validate()?;
        state.board.verify(&digest(&state.spec)?)?;
        state.bounds.validate(state.spec.metric)?;
        if !state.spec.bounds.encloses(state.bounds)
            || state.iterations_completed > state.spec.max_iterations
            || state.units_spent > state.spec.budget_limit
        {
            return Err(invalid("Checkpoint exceeds frozen mission limits."));
        }
        Self::attach(state, parent)
    }

    pub fn result(&self) -> Result<Option<ResearchResult>> {
        let RunStatus::Stopped(reason) = self.status() else {
            return Ok(None);
        };
        let winner = self.best()?;
        let spec_sha256 = self.blackboard().spec_sha256().to_owned();
        let journal_sha256 = self.blackboard().head().to_owned();
        let iterations_completed = self.iterations_completed();
        let units_spent = self.units_spent();
        let sha256 = digest(&(
            &spec_sha256,
            &journal_sha256,
            &winner,
            reason,
            iterations_completed,
            units_spent,
        ))?;
        Ok(Some(ResearchResult {
            reason,
            iterations_completed,
            units_spent,
            winner,
            spec_sha256,
            journal_sha256,
            sha256,
        }))
    }

    pub async fn run(&mut self, router: &ProviderRouter<'_>) -> Result<RunStatus> {
        while self.status() == RunStatus::Running {
            self.advance(router).await?;
        }
        self.observe_limits();
        Ok(self.status())
    }

    /// Execute at most one full round. Dropping an in-flight future leaves a
    /// terminal interrupted checkpoint, so a possibly billed call cannot replay.
    pub async fn advance(&mut self, router: &ProviderRouter<'_>) -> Result<RunStatus> {
        self.advance_round(router, None).await
    }

    /// Use a host tool for each candidate's cutoff. The frozen metric scores
    /// the reading and the configured verifier still decides eligibility.
    pub async fn advance_with_rc_tool(
        &mut self,
        router: &ProviderRouter<'_>,
        tool: &dyn RcCutoffTool,
    ) -> Result<RunStatus> {
        self.advance_round(router, Some(tool)).await
    }

    async fn advance_round(
        &mut self,
        router: &ProviderRouter<'_>,
        tool: Option<&dyn RcCutoffTool>,
    ) -> Result<RunStatus> {
        self.observe_limits();
        if self.status() != RunStatus::Running {
            return Ok(self.status());
        }
        self.state.status = RunStatus::Stopped(StopReason::Interrupted);
        match self.round(router, tool).await {
            Ok(()) => {
                self.state.iterations_completed += 1;
                self.state.status = RunStatus::Running;
                self.observe_limits();
                if self.status() == RunStatus::Running {
                    self.state.status = if self.tolerance_met()? {
                        RunStatus::Stopped(StopReason::ToleranceMet)
                    } else if self.units_spent() == self.spec().budget_limit {
                        RunStatus::Stopped(StopReason::BudgetLimit)
                    } else if self.iterations_completed() == self.spec().max_iterations {
                        RunStatus::Stopped(StopReason::IterationLimit)
                    } else {
                        RunStatus::Running
                    };
                }
            }
            Err(error) => {
                let reason = match error.code {
                    "research_budget" if self.tolerance_met()? => StopReason::ToleranceMet,
                    "research_budget" => StopReason::BudgetLimit,
                    "research_timeout" => StopReason::TimeLimit,
                    "research_cancelled" => StopReason::Cancelled,
                    _ => {
                        self.state.status = RunStatus::Stopped(StopReason::Failed);
                        return Err(error);
                    }
                };
                self.state.status = RunStatus::Stopped(reason);
            }
        }
        Ok(self.state.status)
    }

    fn tolerance_met(&self) -> Result<bool> {
        Ok(self.best()?.is_some_and(|w| {
            w.measurement.absolute_error_hz <= self.spec().stopping.absolute_tolerance_hz
        }))
    }

    fn check_active(&self, cancel: &CancellationToken) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        if Instant::now() >= self.deadline {
            return Err(timeout());
        }
        Ok(())
    }

    async fn round(
        &mut self,
        router: &ProviderRouter<'_>,
        tool: Option<&dyn RcCutoffTool>,
    ) -> Result<()> {
        let iteration = self.state.iterations_completed + 1;
        let incumbent = self.best()?.map(|w| (w.parameters, w.measurement));
        let bounds = self.state.bounds;
        let metric = self.spec().metric;
        let objective = self.spec().objective.clone();
        let mut dag = ResearchDag::new(&self.cancel);
        dag.add(Task::Plan, &[])?;
        while let Some(id) = dag.ready().first().copied() {
            let token = dag.start(id).map_err(|err| {
                if self.cancel.is_cancelled() {
                    cancelled()
                } else {
                    err
                }
            })?;
            self.check_active(&token)?;
            match dag.nodes()[id].task {
                Task::Plan => {
                    let assignment = Assignment::Chief {
                        objective: &objective,
                        iteration,
                        metric,
                        bounds,
                        incumbent,
                    };
                    let (execution, Reply::Hypothesis(text)) =
                        self.delegate(router, &token, iteration, assignment).await?
                    else {
                        return Err(invalid("Expected a chief hypothesis."));
                    };
                    let hypothesis = self
                        .state
                        .board
                        .append(iteration, JournalEvent::Hypothesis { execution, text })?;
                    for role in [ResearchRole::Worker, ResearchRole::Moonshot] {
                        if self.spec().roles.contains_key(&role) {
                            dag.add(Task::Propose { role, hypothesis }, &[id])?;
                        }
                    }
                }
                Task::Propose { role, hypothesis } => {
                    let JournalEvent::Hypothesis { text, .. } =
                        &self.blackboard().entries()[hypothesis].event
                    else {
                        return Err(invalid("Expected a recorded hypothesis."));
                    };
                    let text = text.clone();
                    let assignment = Assignment::Propose {
                        role,
                        objective: &objective,
                        hypothesis: &text,
                        iteration,
                        bounds,
                        metric,
                        incumbent,
                    };
                    let (
                        execution,
                        Reply::Proposals {
                            candidates,
                            self_assessment,
                        },
                    ) = self.delegate(router, &token, iteration, assignment).await?
                    else {
                        return Err(invalid("Expected candidate proposals."));
                    };
                    let mut ids = Vec::new();
                    for parameters in candidates {
                        let candidate = self.state.board.append(
                            iteration,
                            JournalEvent::Candidate {
                                execution,
                                hypothesis,
                                parameters,
                            },
                        )?;
                        ids.push(candidate);
                        dag.add(Task::Evaluate { candidate }, &[id])?;
                    }
                    self.state.board.append(
                        iteration,
                        JournalEvent::UnverifiedSelfAssessment {
                            execution,
                            candidates: ids,
                            text: self_assessment,
                        },
                    )?;
                }
                Task::Evaluate { candidate } => {
                    let parameters = self.blackboard().parameters(candidate)?;
                    let measurement = if let Some(tool) = tool {
                        let digest = &self.blackboard().entries()[candidate].sha256;
                        let cutoff = tokio::select! {
                            biased;
                            _ = token.cancelled() => return Err(cancelled()),
                            _ = tokio::time::sleep_until(self.deadline) => return Err(timeout()),
                            hz = tool.measure_hz(parameters, digest, &token) => hz?,
                        };
                        self.check_active(&token)?;
                        metric.score_cutoff(cutoff)?
                    } else {
                        metric.evaluate(parameters)?
                    };
                    let evaluation = self.state.board.append(
                        iteration,
                        JournalEvent::DeterministicEvaluation {
                            candidate,
                            measurement,
                        },
                    )?;
                    dag.add(Task::Verify { evaluation }, &[id])?;
                }
                Task::Verify { evaluation } => {
                    let (candidate, measurement) = self.blackboard().evaluated(evaluation)?;
                    let parameters = self.blackboard().parameters(candidate)?;
                    let assignment = Assignment::Verify {
                        parameters,
                        metric,
                        measurement,
                    };
                    let (execution, Reply::Verdict { accepted, note }) =
                        self.delegate(router, &token, iteration, assignment).await?
                    else {
                        return Err(invalid("Expected a verifier verdict."));
                    };
                    self.state.board.append(
                        iteration,
                        JournalEvent::VerifierVerdict {
                            execution,
                            evaluation,
                            accepted,
                            note,
                        },
                    )?;
                }
            }
            self.check_active(&token)?;
            dag.complete(id).map_err(|err| {
                if token.is_cancelled() {
                    cancelled()
                } else {
                    err
                }
            })?;
        }
        self.check_active(&self.cancel)
    }

    async fn delegate(
        &mut self,
        router: &ProviderRouter<'_>,
        token: &CancellationToken,
        iteration: u32,
        assignment: Assignment<'_>,
    ) -> Result<(usize, Reply)> {
        let role = assignment.role();
        let binding = self.spec().roles[&role].clone();
        let assignment_sha256 = digest(&assignment)?;
        let endpoints = std::iter::once(binding.primary).chain(binding.fallback);
        let mut endpoints = endpoints.peekable();
        while let Some(endpoint) = endpoints.next() {
            self.check_active(token)?;
            if self.units_spent() >= self.spec().budget_limit {
                return Err(EngineError::new(
                    "research_budget",
                    "Role budget exhausted.",
                ));
            }
            let execution = self.state.board.append(
                iteration,
                JournalEvent::ExecutionStarted {
                    role,
                    endpoint: endpoint.clone(),
                    assignment_sha256: assignment_sha256.clone(),
                },
            )?;
            self.state.units_spent += 1;
            let reply = tokio::select! {
                biased;
                _ = token.cancelled() => Err(cancelled()),
                _ = tokio::time::sleep_until(self.deadline) => Err(timeout()),
                result = router.execute(&endpoint, &assignment) => result,
            };
            match self.check_active(token).and(reply) {
                Ok(reply) => return Ok((execution, reply)),
                Err(err) => {
                    self.state.board.append(
                        iteration,
                        JournalEvent::ExecutionFailed {
                            execution,
                            error_code: err.code.into(),
                        },
                    )?;
                    if !routing::retryable(&err) || endpoints.peek().is_none() {
                        return Err(err);
                    }
                }
            }
        }
        Err(invalid("No role endpoint configured."))
    }
}

fn cancelled() -> EngineError {
    EngineError::new("research_cancelled", "Research task cancelled.")
}
fn timeout() -> EngineError {
    EngineError::new("research_timeout", "Mission deadline elapsed.")
}
