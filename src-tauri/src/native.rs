use athena_core::desktop::{
    EngineKind, LiveEvent, NativeCapabilities, ReplayPage, Snapshot, Started,
};
use athena_core::{EngineError, Event};
use athena_providers::{ConfiguredProvider, Ollama};
use athena_runtime::team::{run_actor_team, TeamLimits, TeamMember, TeamRoute};
use athena_runtime::{
    engineering::bot::Access, run_bot, run_engineering_project, run_project, BotRunInput,
    CancellationToken, Limits, RunInput,
};
use athena_storage::{DesktopStore, Selection};
#[cfg(all(test, unix))]
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use tauri::{AppHandle, Emitter as _, EventTarget, Manager as _};
use tokio::sync::{oneshot, Notify};
use uuid::Uuid;

pub(crate) mod analysis;
pub(crate) mod bots;
pub(crate) mod browser;
pub(crate) mod engineering;
pub(crate) mod extensions;
pub(crate) mod knowledge;
pub(crate) mod publications;
pub(crate) mod research_api;
pub(crate) mod scheduler;
pub(crate) mod team;
#[cfg(test)]
mod test_http;
#[cfg(all(test, unix))]
mod tests;

pub const WINDOW: &str = "native";
const EVENT: &str = "athena-native-event";
const REPLAY_PAGE_SIZE: usize = 128;
const MAX_ACTIVE_RUNS: usize = 4;
type Result<T> = std::result::Result<T, EngineError>;

#[cfg(test)]
fn test_storage_helper() -> Option<PathBuf> {
    cfg!(windows).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/windows-private-storage.exe")
    })
}

#[cfg(test)]
fn open_test_store(root: &Path) -> DesktopStore {
    DesktopStore::open(
        &root.join("private/workspace.sqlite"),
        test_storage_helper(),
    )
    .expect("create a private native desktop test workspace")
}

pub struct NativeHost {
    store: DesktopStore,
    provider: ConfiguredProvider,
    provider_binding: String,
    activity: Mutex<Activity>,
    drained: Notify,
}

#[derive(Default)]
struct Activity {
    stopping: bool,
    sessions: HashMap<String, ActiveSession>,
}

struct ActiveSession {
    run: String,
    cancel: CancellationToken,
    slots: usize,
}

struct Reservation {
    host: Arc<NativeHost>,
    session: String,
    run: String,
    cancel: CancellationToken,
}

enum RunTarget {
    Chief {
        prompt: String,
    },
    Engineering {
        prompt: String,
        approver: engineering::DesktopApprover,
    },
    Bot {
        task: String,
    },
    Team {
        prompt: String,
        members: Vec<team::MemberInput>,
        lead_task: Option<String>,
    },
}

struct RunSpec {
    model: String,
    limits: Limits,
    target: RunTarget,
}

impl Reservation {
    fn release(&self) {
        if let Ok(mut state) = self.host.activity() {
            if state
                .sessions
                .get(&self.session)
                .is_some_and(|active| active.run == self.run)
            {
                state.sessions.remove(&self.session);
                if state.sessions.is_empty() && state.stopping {
                    self.host.drained.notify_one();
                }
            }
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.release();
    }
}

fn native_snapshot(selection: Selection, provider_id: &str) -> Snapshot {
    let local_research = provider_id == "ollama";
    Snapshot {
        engine_kind: EngineKind::Native,
        provider_id: provider_id.to_owned(),
        selection,
        capabilities: NativeCapabilities {
            scoped_routing: true,
            engineering_runs: true,
            attachment_import: true,
            emg_analysis: true,
            numeric_mission: local_research,
            paper_writing: local_research,
            paper_export: true,
            pdf_preview: true,
            figure_preview: true,
            public_pdf_acquisition: true,
            code_mode: true,
            research_knowledge: true,
            projects: true,
            sessions: true,
            model_selection: true,
            streaming: true,
            replay: true,
            cancellation: true,
            descriptive_stats: local_research,
            scheduled_reminders: true,
            reminder_management: true,
            measurement_scheduling: true,
            bot_registry: true,
            bot_direct: true,
            team_mode: local_research,
            extensions: true,
            mention_routing: true,
            paper_discovery: true,
            research_board: true,
            citation_verification: true,
            publications: true,
            system_web_links: browser::AVAILABLE,
        },
    }
}

impl NativeHost {
    #[cfg(test)]
    pub fn open(path: &Path, helper: Option<PathBuf>, endpoint: &str) -> Result<Arc<Self>> {
        Self::with_provider(
            path,
            helper,
            ConfiguredProvider::Ollama(Ollama::new(endpoint)?),
        )
    }

    pub fn with_provider(
        path: &Path,
        helper: Option<PathBuf>,
        provider: ConfiguredProvider,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            provider_binding: provider.binding_id(),
            provider,
            store: DesktopStore::open(path, helper)?,
            activity: Mutex::default(),
            drained: Notify::new(),
        }))
    }

    fn snapshot(&self, mut selection: Selection) -> Snapshot {
        let local = matches!(self.provider, ConfiguredProvider::Ollama(_));
        for project in &mut selection.projects {
            if !project
                .model_binding
                .as_deref()
                .map_or(local, |binding| binding == self.provider_binding)
            {
                project.model = None;
                project.model_tools = false;
            }
        }
        native_snapshot(selection, self.provider.adapter().id())
    }

    fn local_research(&self) -> Result<&Ollama> {
        match &self.provider {
            ConfiguredProvider::Ollama(ollama) => Ok(ollama),
            _ => Err(EngineError::new(
                "unsupported_provider",
                "This research workflow requires the desktop's local Ollama provider.",
            )),
        }
    }

    fn session_model(&self, project: &str, session: &str) -> Result<(String, bool)> {
        self.store.bound_session_model(
            project,
            session,
            &self.provider_binding,
            matches!(self.provider, ConfiguredProvider::Ollama(_)),
        )
    }

    fn bot_model(
        &self,
        project: &str,
        session: &str,
        profile_model: Option<String>,
        profile_tools: bool,
    ) -> Result<(String, bool)> {
        if let Some(model) = profile_model {
            // Legacy bot overrides are unbound local tags. On a hosted provider
            // the current project's explicitly approved model is the authority.
            if !matches!(self.provider, ConfiguredProvider::Ollama(_)) {
                Self::require_approved_model(&self.session_model(project, session)?.0, &model)?;
            }
            return Ok((model, profile_tools));
        }
        self.session_model(project, session)
    }

    fn require_approved_model(approved: &str, bot_model: &str) -> Result<()> {
        if approved != bot_model {
            return Err(EngineError::new(
                "model_binding_changed",
                "Select this model for the project or remove the bot's prior model override.",
            ));
        }
        Ok(())
    }

    fn activity(&self) -> Result<MutexGuard<'_, Activity>> {
        self.activity.lock().map_err(|_| unavailable())
    }

    fn reserve(self: &Arc<Self>, session: &str) -> Result<Reservation> {
        self.reserve_with_slots(session, 1)
    }

    fn reserve_with_slots(self: &Arc<Self>, session: &str, slots: usize) -> Result<Reservation> {
        let mut state = self.activity()?;
        if state.stopping {
            return Err(EngineError::new("shutting_down", "Athena is quitting."));
        }
        if state.sessions.contains_key(session) {
            return Err(EngineError::new(
                "session_busy",
                "Another run owns this session.",
            ));
        }
        if state
            .sessions
            .values()
            .map(|active| active.slots)
            .sum::<usize>()
            + slots
            > MAX_ACTIVE_RUNS
        {
            return Err(EngineError::new(
                "run_limit",
                "Too many active conversations. Wait for one to finish.",
            ));
        }
        let run = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        state.sessions.insert(
            session.to_owned(),
            ActiveSession {
                run: run.clone(),
                cancel: cancel.clone(),
                slots,
            },
        );
        Ok(Reservation {
            host: Arc::clone(self),
            session: session.to_owned(),
            run,
            cancel,
        })
    }

    async fn models(&self) -> Result<Vec<String>> {
        let mut models = self.provider.models().await?;
        models.sort_unstable();
        models.dedup();
        Ok(models)
    }

    async fn select_model(&self, project: &str, model: &str) -> Result<Selection> {
        self.store.require_project(project)?;
        self.store.select_bound_model(
            project,
            model,
            self.model_tools(model).await?,
            Some(&self.provider_binding),
        )
    }

    async fn model_tools(&self, model: &str) -> Result<bool> {
        if !self.provider.models().await?.iter().any(|tag| tag == model) {
            return Err(EngineError::new(
                "model_not_found",
                "Select a model from the configured provider's catalog.",
            ));
        }
        let caps = self.provider.capabilities(model).await?;
        if !caps.streaming() {
            return Err(EngineError::new(
                "unsupported_capability",
                "The selected model does not support chat.",
            ));
        }
        Ok(caps.model_tools_verified())
    }

    async fn send(
        self: &Arc<Self>,
        project: String,
        session: String,
        prompt: String,
        emit: impl FnMut(&str, &Event) + Send + 'static,
    ) -> Result<Started> {
        self.store.require_session_lead(&project, &session, None)?;
        let (model, tools_enabled) = self.session_model(&project, &session)?;
        let limits = Limits {
            tools_enabled,
            ..Limits::default()
        };
        if prompt.trim().is_empty() || prompt.len() > limits.max_context_bytes {
            return Err(EngineError::new(
                "invalid_input",
                "Prompt is empty or exceeds the context budget.",
            ));
        }
        let reservation = self.reserve(&session)?;
        self.start_run(
            project,
            reservation,
            RunSpec {
                model,
                limits,
                target: RunTarget::Chief { prompt },
            },
            emit,
        )
        .await
    }

    async fn start_run(
        self: &Arc<Self>,
        project: String,
        reservation: Reservation,
        spec: RunSpec,
        mut emit: impl FnMut(&str, &Event) + Send + 'static,
    ) -> Result<Started> {
        let host = Arc::clone(self);
        let (reply, admitted) = oneshot::channel();
        tauri::async_runtime::spawn(async move {
            let mut reply = Some(reply);
            let mut last_emitted = 0;
            let mut terminal_emitted = false;
            let session = &reservation.session;
            let on_event = |event: &Event| {
                last_emitted = event.seq;
                match event.kind.as_str() {
                    "run.started" => {
                        if let Some(tx) = reply.take() {
                            let _ = tx.send(Ok(Started {
                                run_id: event.run_id.clone(),
                            }));
                        }
                    }
                    "run.completed" | "run.failed" | "run.cancelled" => {
                        terminal_emitted = true;
                        reservation.release();
                    }
                    _ => {}
                }
                emit(&project, event);
            };
            let result = match &spec.target {
                RunTarget::Chief { prompt } => {
                    run_project(
                        &host.store,
                        &project,
                        host.provider.adapter(),
                        RunInput {
                            session,
                            run: &reservation.run,
                            model: &spec.model,
                            prompt,
                        },
                        &spec.limits,
                        reservation.cancel.clone(),
                        on_event,
                    )
                    .await
                }
                RunTarget::Engineering { prompt, approver } => {
                    run_engineering_project(
                        Access { store: &host.store, project: &project, approver },
                        host.provider.adapter(),
                        RunInput { session, run: &reservation.run, model: &spec.model, prompt },
                        &spec.limits,
                        reservation.cancel.clone(),
                        on_event,
                    ).await
                }
                RunTarget::Bot { task } => {
                    run_bot(
                        &host.store,
                        host.provider.adapter(),
                        BotRunInput {
                            project: &project,
                            session,
                            run: &reservation.run,
                            task,
                            model: &spec.model,
                        },
                        &spec.limits,
                        reservation.cancel.clone(),
                        on_event,
                    )
                    .await
                }
                RunTarget::Team {
                    prompt,
                    members,
                    lead_task,
                } => {
                    let members: Vec<_> = members
                        .iter()
                        .map(|member| TeamMember {
                            bot_id: &member.bot_id,
                            revision: Some(member.revision),
                        })
                        .collect();
                    run_actor_team(
                        &host.store,
                        TeamRoute {
                            project: &project,
                            lead_task: lead_task.as_deref(),
                        },
                        host.provider.adapter(),
                        RunInput {
                            session,
                            run: &reservation.run,
                            model: &spec.model,
                            prompt,
                        },
                        &TeamLimits {
                            members: &members,
                            timeout: spec.limits.timeout,
                            max_tokens: spec.limits.max_tokens.unwrap_or(32_768),
                        },
                        reservation.cancel.clone(),
                        on_event,
                    )
                    .await
                }
            };
            if reply.is_none() && !terminal_emitted {
                // The runtime's lease guard may have committed a terminal event on error.
                if let Ok(page) = host.replay(&project, session, last_emitted, None) {
                    for event in &page.events {
                        emit(&project, event);
                    }
                }
            }
            reservation.release();
            if let Some(tx) = reply {
                let task = match &spec.target {
                    RunTarget::Bot { task } => Some(task),
                    RunTarget::Team { lead_task, .. } => lead_task.as_ref(),
                    RunTarget::Chief { .. } | RunTarget::Engineering { .. } => None,
                };
                if let Some(task) = task {
                    if let Err(error) = host
                        .store
                        .discard_unadmitted_direct_bot_delivery(&project, session, task)
                    {
                        let _ = tx.send(Err(error));
                        return;
                    }
                }
                let _ = tx.send(Err(result.err().unwrap_or_else(unavailable)));
            }
        });
        admitted.await.map_err(|_| unavailable())?
    }

    fn cancel(&self, project: &str, session: &str, run: &str) -> Result<bool> {
        self.store.require_session(project, session)?;
        if let Some(active) = self.activity()?.sessions.get(session) {
            if active.run == run {
                active.cancel.cancel();
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn replay(
        &self,
        project: &str,
        session: &str,
        after: u64,
        through: Option<u64>,
    ) -> Result<ReplayPage> {
        self.store.require_visible_session(project, session)?;
        if let Some(archive) =
            self.store
                .replay_pi_archive(project, session, after, through, REPLAY_PAGE_SIZE)?
        {
            return Ok(ReplayPage {
                events: Vec::new(),
                high_water: archive.high_water,
                archive: Some(archive),
            });
        }
        if through.is_none() {
            self.store.recover_session(project, session)?;
        }
        let journal = self.store.journal();
        let latest = journal.last_seq(session)?;
        let high_water = through.unwrap_or(latest);
        if after > high_water || high_water > latest {
            return Err(EngineError::new(
                "invalid_cursor",
                "Replay cursor is outside the conversation journal.",
            ));
        }
        let count = (high_water - after).min(REPLAY_PAGE_SIZE as u64) as usize;
        let events = if count == 0 {
            Vec::new()
        } else {
            journal.replay_page(session, after, count)?
        };
        if events.len() != count
            || events
                .iter()
                .enumerate()
                .any(|(i, event)| event.seq != after + i as u64 + 1)
        {
            return Err(EngineError::new(
                "replay_gap",
                "Conversation history is missing a recorded event.",
            ));
        }
        Ok(ReplayPage {
            events,
            high_water,
            archive: None,
        })
    }

    pub fn stop(&self) {
        if let Ok(mut state) = self.activity() {
            state.stopping = true;
            for active in state.sessions.values() {
                active.cancel.cancel();
            }
        }
    }

    pub async fn drain(&self) {
        while self
            .activity()
            .is_ok_and(|state| !state.sessions.is_empty())
        {
            self.drained.notified().await;
        }
    }
}

fn unavailable() -> EngineError {
    EngineError::new(
        "native_unavailable",
        "The native desktop workspace is unavailable.",
    )
}

fn host(app: &AppHandle) -> Result<Arc<NativeHost>> {
    app.try_state::<Arc<NativeHost>>()
        .map(|state| Arc::clone(state.inner()))
        .ok_or_else(unavailable)
}

#[tauri::command]
pub async fn native_bootstrap(app: AppHandle) -> Result<Snapshot> {
    let owner = host(&app)?;
    Ok(owner.snapshot(owner.store.selection()?))
}

#[tauri::command]
pub async fn native_create_project(app: AppHandle, name: String) -> Result<Snapshot> {
    let owner = host(&app)?;
    owner
        .store
        .create_project(&Uuid::new_v4().to_string(), &name)
        .map(|selection| owner.snapshot(selection))
}

#[tauri::command]
pub async fn native_select_project(app: AppHandle, project_id: String) -> Result<Snapshot> {
    let owner = host(&app)?;
    owner
        .store
        .select_project(&project_id)
        .map(|selection| owner.snapshot(selection))
}

#[tauri::command]
pub async fn native_create_session(
    app: AppHandle,
    project_id: String,
    name: String,
) -> Result<Snapshot> {
    let owner = host(&app)?;
    owner
        .store
        .create_session(&project_id, &Uuid::new_v4().to_string(), &name)
        .map(|selection| owner.snapshot(selection))
}

#[tauri::command]
pub async fn native_select_session(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<Snapshot> {
    let owner = host(&app)?;
    owner
        .store
        .select_session(&project_id, &session_id)
        .map(|selection| owner.snapshot(selection))
}

#[tauri::command]
pub async fn native_list_models(app: AppHandle) -> Result<Vec<String>> {
    host(&app)?.models().await
}

#[tauri::command]
pub async fn native_select_model(
    app: AppHandle,
    project_id: String,
    model: String,
) -> Result<Snapshot> {
    let owner = host(&app)?;
    owner
        .select_model(&project_id, &model)
        .await
        .map(|selection| owner.snapshot(selection))
}

#[tauri::command]
pub async fn native_send(
    app: AppHandle,
    project_id: String,
    session_id: String,
    prompt: String,
) -> Result<Started> {
    host(&app)?
        .send(project_id, session_id, prompt, emit_to_native(app))
        .await
}

fn emit_to_native(app: AppHandle) -> impl FnMut(&str, &Event) + Send + 'static {
    move |project_id, event| {
        // A missed delivery can be recovered from the committed journal.
        let _ = app.emit_to(
            EventTarget::webview_window(WINDOW),
            EVENT,
            LiveEvent { project_id, event },
        );
    }
}

#[tauri::command]
pub async fn native_cancel(
    app: AppHandle,
    project_id: String,
    session_id: String,
    run_id: String,
) -> Result<bool> {
    host(&app)?.cancel(&project_id, &session_id, &run_id)
}

#[tauri::command]
pub async fn native_replay(
    app: AppHandle,
    project_id: String,
    session_id: String,
    after: u64,
    through: Option<u64>,
) -> Result<ReplayPage> {
    host(&app)?.replay(&project_id, &session_id, after, through)
}
