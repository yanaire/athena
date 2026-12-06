//! Journal-backed research events for a single visible conversation and active run.

use athena_core::{
    research_events::{
        ArtifactEditionRef, ResearchEvent, ResearchEventKind, SurfaceConnection,
        RESEARCH_EVENT_SCHEMA_VERSION,
    },
    surface::VerificationState,
    EngineError, Event,
};
use athena_storage::DesktopStore;
use serde_json::Value;

use super::{unix_ms, Result};

pub const RESEARCH_EVENT_JOURNAL_KIND: &str = "research.event";

pub struct ResearchEventEmitter<'a> {
    store: &'a DesktopStore,
    project: &'a str,
    session: &'a str,
    worker: &'a str,
    execution: &'a str,
    observe: Option<&'a (dyn Fn(&Event) + Sync)>,
}

impl<'a> ResearchEventEmitter<'a> {
    /// Bind event writes to an existing conversation. The journal checks run ownership on append.
    pub fn new(
        store: &'a DesktopStore,
        project: &'a str,
        session: &'a str,
        worker: &'a str,
        execution: &'a str,
        observe: Option<&'a (dyn Fn(&Event) + Sync)>,
    ) -> Result<Self> {
        store.require_writable_session(project, session)?;
        if [worker, execution]
            .into_iter()
            .any(|id| id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control))
        {
            return Err(invalid(
                "Expected a research worker and execution identifier.",
            ));
        }
        Ok(Self {
            store,
            project,
            session,
            worker,
            execution,
            observe,
        })
    }

    /// Persist and then notify the observer with the committed journal envelope.
    pub fn emit(
        &self,
        kind: ResearchEventKind,
        artifact: Option<&ArtifactEditionRef>,
        follow_ai_target: Option<SurfaceConnection>,
        payload: Value,
    ) -> Result<Event> {
        self.store
            .require_writable_session(self.project, self.session)?;
        if kind != ResearchEventKind::VerificationCompleted
            && artifact.is_some_and(|edition| {
                edition.verification_state == VerificationState::IndependentlyVerified
            })
        {
            return Err(EngineError::new(
                "unverified_state_claim",
                "Only verification.completed events may attest IndependentlyVerified.",
            ));
        }
        let follow_ai_target = follow_ai_target.or_else(|| {
            if matches!(
                kind,
                ResearchEventKind::ArtifactPublished | ResearchEventKind::EvidenceOpened
            ) {
                artifact.map(|edition| {
                    SurfaceConnection::for_artifact(self.project, self.session, edition)
                })
            } else {
                None
            }
        });
        let mut research = ResearchEvent {
            schema_version: RESEARCH_EVENT_SCHEMA_VERSION,
            kind,
            project_id: self.project.into(),
            session_id: self.session.into(),
            worker_id: self.worker.into(),
            execution_id: self.execution.into(),
            timestamp_unix_ms: unix_ms()?,
            artifact: artifact.cloned(),
            follow_ai_target,
            payload,
        };
        research.validate()?;
        if let Some(artifact) = &mut research.artifact {
            artifact.sha256 = self.verify_edition(kind, artifact)?;
            if let Some(sha256) = research
                .follow_ai_target
                .as_mut()
                .and_then(|target| target.artifact_sha256.as_mut())
            {
                sha256.clone_from(&artifact.sha256);
            }
        }
        let payload = serde_json::to_value(research)
            .map_err(|_| invalid("Cannot encode a research event."))?;
        let event = self.store.journal().record_event(
            self.session,
            self.execution,
            RESEARCH_EVENT_JOURNAL_KIND,
            &payload,
        )?;
        if let Some(observe) = self.observe {
            observe(&event);
        }
        Ok(event)
    }

    fn verify_edition(
        &self,
        kind: ResearchEventKind,
        artifact: &ArtifactEditionRef,
    ) -> Result<String> {
        let (receipt, _) =
            self.store
                .publication(self.project, &artifact.name, artifact.version)?;
        if !receipt.sha256.eq_ignore_ascii_case(&artifact.sha256)
            || receipt.media_type != artifact.media_type
        {
            return Err(invalid(
                "The research edition does not match the stored publication.",
            ));
        }
        if kind == ResearchEventKind::ArtifactPublished
            && (receipt.session.as_deref() != Some(self.session)
                || receipt.run.as_deref() != Some(self.execution))
        {
            return Err(invalid(
                "A publication event requires an edition produced by this run.",
            ));
        }
        Ok(receipt.sha256)
    }

    pub fn emit_planned(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ResearchPlanned, None, None, payload)
    }

    pub fn emit_tool_discovered(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ToolDiscovered, None, None, payload)
    }

    pub fn emit_approval_requested(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ApprovalRequested, None, None, payload)
    }

    pub fn emit_tool_started(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ToolStarted, None, None, payload)
    }

    pub fn emit_tool_completed(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ToolCompleted, None, None, payload)
    }

    pub fn emit_evidence_opened(
        &self,
        artifact: Option<&ArtifactEditionRef>,
        follow_ai_target: Option<SurfaceConnection>,
        payload: Value,
    ) -> Result<Event> {
        self.emit(
            ResearchEventKind::EvidenceOpened,
            artifact,
            follow_ai_target,
            payload,
        )
    }

    pub fn emit_experiment_started(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ExperimentStarted, None, None, payload)
    }

    pub fn emit_artifact_published(
        &self,
        artifact: &ArtifactEditionRef,
        payload: Value,
    ) -> Result<Event> {
        self.emit(
            ResearchEventKind::ArtifactPublished,
            Some(artifact),
            None,
            payload,
        )
    }

    pub fn emit_verification_completed(
        &self,
        artifact: Option<&ArtifactEditionRef>,
        payload: Value,
    ) -> Result<Event> {
        self.emit(
            ResearchEventKind::VerificationCompleted,
            artifact,
            None,
            payload,
        )
    }

    pub fn emit_paused(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ResearchPaused, None, None, payload)
    }

    pub fn emit_cancelled(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ResearchCancelled, None, None, payload)
    }

    pub fn emit_completed(&self, payload: Value) -> Result<Event> {
        self.emit(ResearchEventKind::ResearchCompleted, None, None, payload)
    }
}

/// Replay typed events after an exclusive cursor in the conversation's existing journal.
pub fn replay_research_events(
    store: &DesktopStore,
    project: &str,
    session: &str,
    after_seq: u64,
) -> Result<Vec<ResearchEvent>> {
    store.require_visible_session(project, session)?;
    store
        .journal()
        .replay(session, after_seq)?
        .into_iter()
        .filter(|event| event.kind == RESEARCH_EVENT_JOURNAL_KIND)
        .map(|event| {
            let research: ResearchEvent = serde_json::from_value(event.payload)
                .map_err(|_| invalid("Cannot decode a research event."))?;
            research.validate()?;
            if research.project_id != project
                || research.session_id != session
                || research.session_id != event.session_id
                || research.execution_id != event.run_id
            {
                return Err(invalid("Research event scope does not match its journal."));
            }
            Ok(research)
        })
        .collect()
}

fn invalid(message: &'static str) -> EngineError {
    EngineError::new("invalid_research_event", message)
}
