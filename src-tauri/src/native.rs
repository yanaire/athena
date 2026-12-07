use athena_core::desktop::{
    AppearancePreferences, EngineKind, LiveEvent, NativeCapabilities, ProjectTemplate, ReplayPage,
    Snapshot, Started,
};
use athena_core::{EngineError, Event};
use athena_providers::ConfiguredProvider;
#[cfg(test)]
use athena_providers::Ollama;
use athena_research::autonomous::tool_discovery::{registered_tools, ResearchToolCatalog};
use athena_runtime::team::{
    run_routed_actor_team_with_tools, RoutedTeam, TeamLimits, TeamMember, TeamRoute,
    TeamWorkerRoute,
};
use athena_runtime::{
    chat_tools, engineering::bot::Access, run_bot_with_tools, run_engineering_project,
    run_project_with_tools, BotRunInput, CancellationToken, Limits, RunInput,
};
use athena_storage::{BoundModel, DesktopStore, Selection};
use provider_settings::ProviderRoute;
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
pub(crate) mod autonomous;
pub(crate) mod blobs;
pub(crate) mod bots;
pub(crate) mod browser;
pub(crate) mod browser_use;
mod chat_approval;
mod chat_browser;
pub(crate) mod chat_mcp;
pub mod chatgpt_oauth;
pub(crate) mod compute;
pub(crate) mod computer_use;
pub(crate) mod embedded_browser;
pub(crate) mod engineering;
pub(crate) mod engineering_v2;
pub(crate) mod extensions;
pub(crate) mod knowledge;
pub(crate) mod local_ai;
pub(crate) mod local_workspace;
pub(crate) mod migration;
mod multimodal;
pub(crate) mod notebook;
pub(crate) mod plugin_sdk;
pub(crate) mod provider_settings;
pub(crate) mod pty_terminal;
pub(crate) mod publications;
pub(crate) mod research_api;
pub(crate) mod research_bundle;
pub(crate) mod scheduler;
pub(crate) mod signal_rms;
pub(crate) mod study;
pub(crate) mod team;
#[cfg(test)]
mod test_http;
#[cfg(all(test, unix))]
mod tests;
pub(crate) mod workspace_state;

pub const WINDOW: &str = "native";
const EVENT: &str = "athena-native-event";
const REPLAY_PAGE_SIZE: usize = 128;
const MAX_ACTIVE_RUNS: usize = 4;
type Result<T> = std::result::Result<T, EngineError>;

#[cfg(test)]
fn test_storage_helper() -> Option<PathBuf> {
    cfg!(windows).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../native/bin/windows-private-storage.exe")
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
    pub(crate) windows_storage_helper: Option<PathBuf>,
    migration_backups: PathBuf,
    launcher: Result<ConfiguredProvider>,
    launcher_id: String,
    provider_edit: Mutex<()>,
    study_ollama_catalog: Mutex<Option<(String, Vec<String>)>>,
    chat_mcp_approval: tokio::sync::Mutex<()>,
    notebook_kernels: notebook::ProjectKernels,
    activity: Mutex<Activity>,
    drained: Notify,
}

#[derive(Default)]
struct Activity {
    stopping: bool,
    sessions: HashMap<String, ActiveSession>,
}

struct ActiveSession {
    provider_profile_ids: Vec<String>,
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
    ChiefWithImages {
        prompt: String,
        images: multimodal::RunImages,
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
        members: Vec<team::ResolvedMember>,
        lead_task: Option<String>,
    },
}

struct RunSpec {
    route: ProviderRoute,
    model: String,
    limits: Limits,
    target: RunTarget,
    chat_tools: Vec<Box<dyn chat_tools::Tool>>,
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

fn native_snapshot(
    selection: Selection,
    provider_id: String,
    active_provider_profile_id: Option<String>,
    provider_ready: bool,
    study_ready: bool,
    managed_storage_path: String,
) -> Snapshot {
    let research_ready =
        provider_ready && research_api::workflow::supports_research_receipts(&provider_id);
    let tool_model_ready = provider_ready
        && selection.projects.iter().any(|project| {
            Some(project.id.as_str()) == selection.selected_project_id.as_deref()
                && project.model.is_some()
                && project.model_tools
        });
    Snapshot {
        engine_kind: EngineKind::Native,
        provider_id,
        active_provider_profile_id,
        managed_storage_path,
        selection,
        capabilities: NativeCapabilities {
            workspace_shell: true,
            appearance_preferences: true,
            plugin_execution: cfg!(target_os = "linux"),
            scoped_routing: true,
            engineering_runs: true,
            attachment_import: true,
            autonomous_study: cfg!(unix) && study_ready,
            emg_analysis: true,
            numeric_mission: research_ready,
            paper_writing: research_ready,
            paper_export: true,
            pdf_preview: true,
            figure_preview: true,
            public_pdf_acquisition: true,
            code_mode: true,
            research_knowledge: true,
            projects: true,
            sessions: true,
            model_selection: true,
            native_provider_settings: true,
            streaming: true,
            replay: true,
            cancellation: true,
            chat_mcp: true,
            descriptive_stats: tool_model_ready,
            scheduled_reminders: true,
            reminder_management: true,
            measurement_scheduling: true,
            bot_registry: true,
            bot_direct: true,
            team_mode: tool_model_ready,
            optimize: true,
            extensions: true,
            mention_routing: true,
            paper_discovery: true,
            literature_evidence: true,
            research_board: true,
            citation_verification: true,
            publications: true,
            system_web_links: browser::AVAILABLE,
        },
    }
}

impl NativeHost {
    fn study_tool_catalog(
        &self,
        app: &AppHandle,
        project: &str,
        session: &str,
    ) -> Result<ResearchToolCatalog> {
        let tools = registered_tools(
            &self.store,
            project,
            session,
            chat_tools::Capabilities {
                attachment: None,
                approval: Arc::new(chat_approval::DesktopApproval(app.clone())),
                browser: None,
                freecad: false,
            },
        )?;
        ResearchToolCatalog::new(
            chat_tools::Access {
                store: &self.store,
                project,
                tools: &tools,
            },
            session,
            &[],
            None,
        )
    }

    #[cfg(test)]
    pub fn open(path: &Path, helper: Option<PathBuf>, endpoint: &str) -> Result<Arc<Self>> {
        Self::with_provider(
            path,
            helper,
            ConfiguredProvider::Ollama(Ollama::new(endpoint)?),
        )
    }

    #[cfg(test)]
    fn with_provider(
        path: &Path,
        helper: Option<PathBuf>,
        provider: ConfiguredProvider,
    ) -> Result<Arc<Self>> {
        Self::with_launcher(path, helper, Ok(provider))
    }

    pub fn with_launcher(
        path: &Path,
        helper: Option<PathBuf>,
        launcher: Result<ConfiguredProvider>,
    ) -> Result<Arc<Self>> {
        let launcher_id = match &launcher {
            Ok(adapter) => adapter.adapter().id().to_owned(),
            Err(_) => std::env::var("ATHENA_NATIVE_PROVIDER")
                .ok()
                .and_then(|id| id.parse::<athena_providers::ProviderKind>().ok())
                .map_or("ollama", |kind| kind.id())
                .to_owned(),
        };
        Ok(Arc::new(Self {
            launcher,
            launcher_id,
            provider_edit: Mutex::default(),
            study_ollama_catalog: Mutex::default(),
            chat_mcp_approval: tokio::sync::Mutex::default(),
            notebook_kernels: notebook::ProjectKernels::default(),
            windows_storage_helper: helper.clone(),
            store: DesktopStore::open(path, helper)?,
            migration_backups: path.with_file_name("migration-backups"),
            activity: Mutex::default(),
            drained: Notify::new(),
        }))
    }

    fn snapshot(&self, mut selection: Selection) -> Result<Snapshot> {
        let (provider_id, profile_id, binding, ready) = self.provider_selection()?;
        let legacy = profile_id.is_none() && provider_id == "ollama" && binding.is_some();
        for project in &mut selection.projects {
            if !project
                .model_binding
                .as_deref()
                .map_or(legacy, |selected| binding.as_deref() == Some(selected))
            {
                project.model = None;
                project.model_tools = false;
                project.reasoning_level = None;
            }
        }
        let local_catalog = self
            .study_ollama_catalog
            .lock()
            .map_err(|_| unavailable())?;
        let ollama_ready = provider_id == "ollama"
            && ready
            && local_catalog
                .as_ref()
                .is_some_and(|(catalog_binding, models)| {
                    binding.as_ref() == Some(catalog_binding)
                        && selection.projects.iter().any(|project| {
                            Some(&project.id) == selection.selected_project_id.as_ref()
                                && project
                                    .model
                                    .as_ref()
                                    .is_some_and(|model| models.contains(model))
                        })
                });
        Ok(native_snapshot(
            selection,
            provider_id,
            profile_id,
            ready,
            ollama_ready || chatgpt_oauth::last_known_chatgpt_ready(),
            self.store
                .storage_directory()
                .to_string_lossy()
                .into_owned(),
        ))
    }

    fn change_selection(
        &self,
        change: impl FnOnce(&DesktopStore) -> Result<Selection>,
    ) -> Result<Snapshot> {
        let ((), selection) = self
            .notebook_kernels
            .change_selection(|| Ok(((), change(&self.store)?)))?;
        self.snapshot(selection)
    }

    fn session_model(
        &self,
        route: &ProviderRoute,
        project: &str,
        session: &str,
    ) -> Result<BoundModel> {
        self.store.bound_session_selection(
            project,
            session,
            route.binding(),
            route.legacy_unbound_model(),
        )
    }

    fn reserve_for_provider(
        self: &Arc<Self>,
        route: &ProviderRoute,
        session: &str,
        slots: usize,
        project_model: Option<(&str, &BoundModel)>,
    ) -> Result<Reservation> {
        let _edit = self.provider_edit()?;
        self.require_active_provider(route)?;
        if let Some((project, model)) = project_model {
            self.require_project_model(route, project, session, model)?;
        }
        self.reserve_slots(session, slots, route.profile_id())
    }

    fn require_project_model(
        &self,
        route: &ProviderRoute,
        project: &str,
        session: &str,
        expected: &BoundModel,
    ) -> Result<()> {
        let current = self.session_model(route, project, session)?;
        if current.model != expected.model || current.reasoning_level != expected.reasoning_level {
            return Err(EngineError::new(
                "model_binding_changed",
                "The project model changed. Review the selection and try again.",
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
        self.reserve_slots(session, slots, None)
    }

    fn reserve_slots(
        self: &Arc<Self>,
        session: &str,
        slots: usize,
        provider_profile_id: Option<&str>,
    ) -> Result<Reservation> {
        self.reserve_slots_for_providers(session, slots, provider_profile_id.into_iter().collect())
    }

    fn reserve_slots_for_providers(
        self: &Arc<Self>,
        session: &str,
        slots: usize,
        provider_profile_ids: Vec<&str>,
    ) -> Result<Reservation> {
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
                provider_profile_ids: provider_profile_ids
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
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

    #[cfg(all(test, unix))]
    async fn send(
        self: &Arc<Self>,
        project: String,
        session: String,
        prompt: String,
        emit: impl FnMut(&str, &Event) + Send + 'static,
    ) -> Result<Started> {
        self.send_with_images(project, session, prompt, None, emit)
            .await
    }

    async fn send_with_images(
        self: &Arc<Self>,
        project: String,
        session: String,
        prompt: String,
        image_editions: Option<Vec<multimodal::ImageEditionInput>>,
        emit: impl FnMut(&str, &Event) + Send + 'static,
    ) -> Result<Started> {
        self.store.require_session_lead(&project, &session, None)?;
        let mut route = self.active_provider()?;
        let selected = self.session_model(&route, &project, &session)?;
        let mut limits = Limits::default();
        if prompt.trim().is_empty() || prompt.len() > limits.max_context_bytes {
            return Err(EngineError::new(
                "invalid_input",
                "Prompt is empty or exceeds the context budget.",
            ));
        }
        limits.tools_enabled = selected.tools
            && (route.legacy_unbound_model() || route.model_tools(&selected.model).await?);
        let images = multimodal::load(
            self,
            &route.provider,
            &selected.model,
            &project,
            image_editions,
        )
        .await?;
        route.prepare_model(&selected).await?;
        let reservation =
            self.reserve_for_provider(&route, &session, 1, Some((&project, &selected)))?;
        let target = match images {
            Some(images) => RunTarget::ChiefWithImages { prompt, images },
            None => RunTarget::Chief { prompt },
        };
        self.start_run(
            project,
            reservation,
            RunSpec {
                route,
                model: selected.model,
                limits,
                target,
                chat_tools: Vec::new(),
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
            let images = match &spec.target {
                RunTarget::ChiefWithImages { images, .. } => Some(images),
                _ => None,
            };
            let on_event = |event: &Event| {
                last_emitted = event.seq;
                match event.kind.as_str() {
                    "run.started" => {
                        let recorded = images
                            .map(|images| {
                                host.store.journal().record_event(
                                    session,
                                    &event.run_id,
                                    "run.images_attached",
                                    &images.metadata,
                                )
                            })
                            .transpose();
                        if recorded.is_err() {
                            reservation.cancel.cancel();
                        }
                        if let Some(tx) = reply.take() {
                            let _ = tx.send(
                                recorded
                                    .as_ref()
                                    .map(|_| Started {
                                        run_id: event.run_id.clone(),
                                    })
                                    .map_err(Clone::clone),
                            );
                        }
                        if let Ok(Some(attached)) = recorded {
                            emit(&project, event);
                            last_emitted = attached.seq;
                            emit(&project, &attached);
                            return;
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
            let tool_access = chat_tools::Access {
                store: &host.store,
                project: &project,
                tools: &spec.chat_tools,
            };
            let result = match &spec.target {
                RunTarget::Chief { prompt } | RunTarget::ChiefWithImages { prompt, .. } => {
                    let provider = spec.route.provider().adapter();
                    let attached = images.map(|images| {
                        athena_providers::WithRunImages::new(provider, &images.parts)
                    });
                    run_project_with_tools(
                        tool_access,
                        attached.as_ref().map_or(provider, |provider| provider),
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
                        Access {
                            store: &host.store,
                            project: &project,
                            approver,
                        },
                        spec.route.provider().adapter(),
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
                RunTarget::Bot { task } => {
                    run_bot_with_tools(
                        tool_access,
                        spec.route.provider().adapter(),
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
                    let worker_routes: Vec<_> = members
                        .iter()
                        .map(|member| TeamWorkerRoute {
                            bot_id: &member.bot_id,
                            revision: member.revision,
                            provider: member.resolved.route.provider().adapter(),
                            model: &member.resolved.selected.model,
                        })
                        .collect();
                    let members: Vec<_> = members
                        .iter()
                        .map(|member| TeamMember {
                            bot_id: &member.bot_id,
                            revision: Some(member.revision),
                        })
                        .collect();
                    run_routed_actor_team_with_tools(
                        tool_access,
                        TeamRoute {
                            project: &project,
                            lead_task: lead_task.as_deref(),
                        },
                        RoutedTeam {
                            lead: spec.route.provider().adapter(),
                            workers: &worker_routes,
                        },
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
                    RunTarget::Chief { .. }
                    | RunTarget::ChiefWithImages { .. }
                    | RunTarget::Engineering { .. } => None,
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

    fn cancel_profile_runs(&self, id: &str) {
        if let Ok(activity) = self.activity() {
            for run in activity
                .sessions
                .values()
                .filter(|run| run.provider_profile_ids.iter().any(|profile| profile == id))
            {
                run.cancel.cancel();
            }
        }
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

#[allow(dead_code)]
pub(crate) fn require_selected_project(store: &DesktopStore, project_id: &str) -> Result<()> {
    store.require_project(project_id)?;
    if store.selection()?.selected_project_id.as_deref() != Some(project_id) {
        return Err(EngineError::new(
            "project_mismatch",
            "Active project does not match the requested project scope.",
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn native_bootstrap(app: AppHandle) -> Result<Snapshot> {
    let owner = host(&app)?;
    if cfg!(unix) {
        let local = async {
            if let Ok(route) = owner.active_provider() {
                if route.is_ollama() {
                    let models = tokio::time::timeout(
                        provider_settings::STUDY_PROBE_TIMEOUT,
                        route.models(),
                    )
                    .await
                    .unwrap_or_else(|_| {
                        Err(EngineError::new(
                            "provider_timeout",
                            "Ollama model catalog check timed out.",
                        ))
                    });
                    let _ = owner.checked_models(&route, models);
                }
            }
        };
        let _ = tokio::join!(local, chatgpt_oauth::current_model());
    }
    owner.snapshot(owner.store.selection()?)
}

#[tauri::command]
pub async fn native_create_project(
    app: AppHandle,
    name: String,
    description: Option<String>,
    template: Option<ProjectTemplate>,
    local_path: Option<String>,
) -> Result<Snapshot> {
    let project_id = Uuid::new_v4().to_string();
    let starter_session = template.map(|ProjectTemplate::Research| Uuid::new_v4().to_string());
    let snapshot = host(&app)?.change_selection(|store| {
        store.create_project_with_setup(
            &project_id,
            &name,
            description.as_deref(),
            starter_session.as_deref().map(|id| (id, "Research notes")),
        )
    })?;
    let _ = local_workspace::ensure_project_dir(&app, &project_id, &name, local_path.as_deref());
    Ok(snapshot)
}

#[tauri::command]
pub async fn native_load_appearance_preferences(
    app: AppHandle,
) -> Result<Option<AppearancePreferences>> {
    host(&app)?.store.appearance_preferences()
}

#[tauri::command]
pub async fn native_save_appearance_preferences(
    app: AppHandle,
    preferences: AppearancePreferences,
) -> Result<()> {
    host(&app)?.store.save_appearance_preferences(&preferences)
}

#[tauri::command]
pub async fn native_select_project(app: AppHandle, project_id: String) -> Result<Snapshot> {
    host(&app)?.change_selection(|store| store.select_project(&project_id))
}

#[tauri::command]
pub async fn native_create_session(
    app: AppHandle,
    project_id: String,
    name: String,
) -> Result<Snapshot> {
    host(&app)?.change_selection(|store| {
        store.create_session(&project_id, &Uuid::new_v4().to_string(), &name)
    })
}

#[tauri::command]
pub async fn native_select_session(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<Snapshot> {
    host(&app)?.change_selection(|store| store.select_session(&project_id, &session_id))
}

#[tauri::command]
pub async fn native_rename_session(
    app: AppHandle,
    project_id: String,
    session_id: String,
    name: String,
) -> Result<Snapshot> {
    let owner = host(&app)?;
    let selection = owner
        .store
        .rename_session_any(&project_id, &session_id, &name)?;
    if let Some(project) = selection.projects.iter().find(|p| p.id == project_id) {
        let _ = local_workspace::rename_session_dir(
            &app,
            &project_id,
            &project.name,
            &session_id,
            &name,
        );
    }
    owner.snapshot(selection)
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
        .and_then(|selection| owner.snapshot(selection))
}

#[tauri::command]
pub async fn native_send(
    app: AppHandle,
    project_id: String,
    session_id: String,
    prompt: String,
    image_editions: Option<Vec<multimodal::ImageEditionInput>>,
) -> Result<Started> {
    host(&app)?
        .send_with_images(
            project_id,
            session_id,
            prompt,
            image_editions,
            emit_to_native(app),
        )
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
