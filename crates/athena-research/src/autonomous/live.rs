//! Immutable session-scoped checkpoints. The next sequence name is claimed in
//! an immediate SQLite transaction, including before the first external effect.
use super::*;
use athena_providers::ConfiguredProvider;
use athena_storage::{
    publication::{Publication, PublicationCursor, Receipt},
    DesktopStore,
};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct MissionScope {
    pub(super) project: String,
    session: String,
    id: Uuid,
    prefix: String,
}

impl MissionScope {
    pub fn new(project: &str, session: &str, id: &str) -> Result<Self> {
        let id = Uuid::parse_str(id).map_err(|_| invalid("Invalid mission reference."))?;
        Ok(Self {
            project: project.into(),
            session: session.into(),
            id,
            prefix: format!("mission-{}-", digest(&(project, session, id.to_string()))?),
        })
    }

    pub fn id(&self) -> String {
        self.id.to_string()
    }

    pub fn require_active(store: &DesktopStore, project: &str, session: &str) -> Result<()> {
        let selection = store.selection()?;
        if selection.selected_project_id.as_deref() != Some(project)
            || selection.selected_session_id.as_deref() != Some(session)
        {
            return Err(invalid("Open the mission’s project and conversation."));
        }
        store.require_session_lead(project, session, None)
    }

    pub(super) fn measurement_name(&self, candidate: &str) -> String {
        format!("rc-{}{}.json", self.prefix, candidate)
    }

    fn name(&self, revision: u64) -> String {
        // Latest first in DesktopStore's indexed publication cursor.
        format!("{}{:020}.json", self.prefix, u64::MAX - revision)
    }
}

#[derive(Serialize, Deserialize)]
enum Saved {
    Draft(AutonomousMissionSpec),
    Boundary { checkpoint: String, in_flight: bool },
}

pub struct DurableMission {
    scope: MissionScope,
    revision: u64,
    draft: Option<AutonomousMissionSpec>,
    engine: Option<ResearchEngine>,
    in_flight: bool,
}

impl DurableMission {
    pub fn create(
        store: &DesktopStore,
        project: &str,
        session: &str,
        spec: AutonomousMissionSpec,
    ) -> Result<Self> {
        store.require_session_lead(project, session, None)?;
        spec.validate()?;
        let scope = MissionScope::new(project, session, &Uuid::new_v4().to_string())?;
        let mut mission = Self {
            scope,
            revision: 0,
            draft: Some(spec.clone()),
            engine: None,
            in_flight: false,
        };
        mission.write(store, Saved::Draft(spec))?;
        Ok(mission)
    }

    pub fn load(
        store: &DesktopStore,
        scope: MissionScope,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        store.require_session_lead(&scope.project, &scope.session, None)?;
        let page = store.publications_page(
            &scope.project,
            Some(&PublicationCursor {
                name: scope.prefix.clone(),
                version: 1,
            }),
        )?;
        let receipt = page
            .editions
            .first()
            .filter(|r| r.name.starts_with(&scope.prefix))
            .ok_or_else(|| {
                EngineError::new(
                    "mission_not_found",
                    "Mission unavailable in this conversation.",
                )
            })?;
        let revision = receipt
            .name
            .strip_prefix(&scope.prefix)
            .and_then(|s| s.strip_suffix(".json"))
            .and_then(|s| s.parse::<u64>().ok())
            .map(|n| u64::MAX - n)
            .ok_or_else(|| invalid("Invalid checkpoint sequence."))?;
        let (_, bytes) = store.publication(&scope.project, &scope.name(revision), 1)?;
        let saved =
            serde_json::from_slice(&bytes).map_err(|_| invalid("Malformed stored mission."))?;
        let (draft, engine, in_flight) = match saved {
            Saved::Draft(spec) => (Some(spec), None, false),
            Saved::Boundary {
                checkpoint,
                in_flight,
            } => (
                None,
                Some(ResearchEngine::restore(checkpoint.as_bytes(), cancel)?),
                in_flight,
            ),
        };
        Ok(Self {
            scope,
            revision,
            draft,
            engine,
            in_flight,
        })
    }

    fn write(&mut self, store: &DesktopStore, saved: Saved) -> Result<()> {
        store.require_session_lead(&self.scope.project, &self.scope.session, None)?;
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Mission sequence exhausted."))?;
        let name = self.scope.name(next);
        let bytes = serde_json::to_vec(&saved).map_err(|_| invalid("Cannot encode mission."))?;
        if !store.publish_initial_unless(
            &self.scope.project,
            Publication {
                name: &name,
                media_type: "application/json",
                bytes: &bytes,
            },
            &name,
        )? {
            return Err(EngineError::new(
                "mission_changed",
                "Reload the current mission checkpoint.",
            ));
        }
        self.revision = next;
        Ok(())
    }

    fn save(&mut self, store: &DesktopStore, in_flight: bool) -> Result<()> {
        let engine = self.engine_mut()?;
        let checkpoint = String::from_utf8(engine.checkpoint()?)
            .map_err(|_| invalid("Invalid checkpoint encoding."))?;
        self.write(
            store,
            Saved::Boundary {
                checkpoint,
                in_flight,
            },
        )?;
        self.in_flight = in_flight;
        Ok(())
    }

    pub fn scope(&self) -> &MissionScope {
        &self.scope
    }

    pub fn spec(&self) -> &AutonomousMissionSpec {
        match &self.draft {
            Some(spec) => spec,
            None => self
                .engine
                .as_ref()
                .expect("a started mission has an engine")
                .spec(),
        }
    }

    pub fn engine(&self) -> Option<&ResearchEngine> {
        self.engine.as_ref()
    }

    fn engine_mut(&mut self) -> Result<&mut ResearchEngine> {
        self.engine
            .as_mut()
            .ok_or_else(|| invalid("Start the mission first."))
    }

    pub fn in_flight(&self) -> bool {
        self.in_flight
    }

    pub fn start(&mut self, store: &DesktopStore, cancel: &CancellationToken) -> Result<()> {
        let spec = self
            .draft
            .as_ref()
            .ok_or_else(|| invalid("Mission already started."))?;
        self.engine = Some(ResearchEngine::new(spec.clone(), cancel)?);
        self.draft = None;
        self.save(store, false)
    }

    pub fn steer(&mut self, store: &DesktopStore, directive: SteeringDirective) -> Result<()> {
        self.engine_mut()?.steer(directive)?;
        self.save(store, false)
    }

    pub fn cancel(&mut self, store: &DesktopStore) -> Result<()> {
        if let Some(spec) = self.draft.take() {
            self.engine = Some(ResearchEngine::new(spec, &CancellationToken::new())?);
        }
        let engine = self.engine_mut()?;
        engine.cancel.cancel();
        self.save(store, false)
    }

    pub async fn advance_configured(
        &mut self,
        store: &DesktopStore,
        binding: &str,
        provider: &ConfiguredProvider,
    ) -> Result<RunStatus> {
        let mut router = ProviderRouter::default();
        router.register_as(binding, provider.adapter())?;
        self.advance(store, &router).await
    }

    pub async fn advance(
        &mut self,
        store: &DesktopStore,
        router: &ProviderRouter<'_>,
    ) -> Result<RunStatus> {
        let status = self.engine_mut()?.status();
        if status != RunStatus::Running {
            return Ok(status);
        }
        // If the host dies or drops this future, readers see an interrupted
        // terminal boundary. Only this instance may commit the round's outcome.
        self.engine_mut()?.state.status = RunStatus::Stopped(StopReason::Interrupted);
        self.save(store, true)?;
        self.engine_mut()?.state.status = RunStatus::Running;
        let tool = measurement::RcSweep {
            store,
            scope: self.scope.clone(),
        };
        let outcome = self.engine_mut()?.advance_with_rc_tool(router, &tool).await;
        self.save(store, false)?;
        outcome
    }

    /// Return only measurement editions referenced by this mission's journal.
    pub fn artifact(&self, store: &DesktopStore, candidate: usize) -> Result<Receipt> {
        store.require_session_lead(&self.scope.project, &self.scope.session, None)?;
        let entry = self
            .engine()
            .and_then(|e| e.blackboard().entries().get(candidate))
            .filter(|e| matches!(e.event, JournalEvent::Candidate { .. }))
            .ok_or_else(|| invalid("Missing candidate for measurement."))?;
        let name = self.scope.measurement_name(&entry.sha256);
        store
            .publication(&self.scope.project, &name, 1)
            .map(|(receipt, _)| receipt)
    }
}
