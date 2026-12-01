use super::{
    emit_to_native, host, NativeHost, ProviderRoute, Reservation, Result, RunSpec, RunTarget,
    Started,
};
use athena_core::{EngineError, Event};
use athena_runtime::Limits;
use athena_storage::{BotDispatch, BotDraft, BotProfile, BoundModel};
use serde::{Deserialize, Deserializer};
use std::{sync::Arc, time::Duration};
use tauri::AppHandle;
use uuid::Uuid;

#[derive(Deserialize)]
pub(crate) struct ProfileInput {
    pub(super) name: String,
    pub(super) role: String,
    pub(super) instructions: String,
    pub(super) enabled: bool,
    pub(super) model: Option<String>,
    #[serde(
        default,
        rename = "providerProfileId",
        alias = "provider_profile_id",
        deserialize_with = "optional_setting"
    )]
    pub(super) provider_profile_id: Option<Option<String>>,
    #[serde(
        default,
        rename = "reasoningLevel",
        alias = "reasoning_level",
        deserialize_with = "optional_setting"
    )]
    pub(super) reasoning_level: Option<Option<String>>,
}

fn optional_setting<'de, D: Deserializer<'de>>(
    de: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::deserialize(de).map(Some)
}

impl ProfileInput {
    fn draft(&self) -> Result<BotDraft<'_>> {
        Ok(BotDraft {
            name: &self.name,
            role: self.role.parse()?,
            instructions: &self.instructions,
            enabled: self.enabled,
        })
    }
}

pub(super) struct ResolvedBotRoute {
    pub(super) route: ProviderRoute,
    pub(super) selected: BoundModel,
    explicit: bool,
    project_selection: Option<BoundModel>,
}

impl ResolvedBotRoute {
    pub(super) async fn prepare(&mut self) -> Result<()> {
        let caps = self.route.model_capabilities(&self.selected.model).await?;
        self.selected.tools &= caps.model_tools_verified();
        self.route.prepare_model(&self.selected).await
    }
}

impl NativeHost {
    pub(super) async fn save_bot(
        &self,
        project: &str,
        existing: Option<(&str, i64)>,
        profile: ProfileInput,
    ) -> Result<BotProfile> {
        self.store.require_project(project)?;
        let draft = profile.draft()?;
        let previous = existing
            .map(|(bot, revision)| {
                let current = self.store.bot(project, bot)?;
                if current.revision != revision {
                    return Err(EngineError::new(
                        "bot_revision_changed",
                        "The bot profile has changed.",
                    ));
                }
                Ok(current)
            })
            .transpose()?;
        let previous_provider = previous
            .as_ref()
            .and_then(|bot| bot.provider_profile_id.as_deref());
        let previous_reasoning = previous
            .as_ref()
            .and_then(|bot| bot.reasoning_level.as_deref());
        let provider = profile
            .provider_profile_id
            .as_ref()
            .map_or(previous_provider, |id| id.as_deref());
        let reasoning = profile
            .reasoning_level
            .as_ref()
            .map_or(previous_reasoning, |level| level.as_deref());
        let edits_route =
            profile.provider_profile_id.is_some() || profile.reasoning_level.is_some();
        let tag = profile.model.as_deref().or_else(|| {
            if provider != previous_provider {
                return None;
            }
            previous.as_ref().and_then(|bot| bot.model.as_deref())
        });
        let resolved = if profile.model.is_some()
            || (edits_route && (provider.is_some() || reasoning.is_some() || tag.is_some()))
        {
            let route = self.provider(provider)?;
            let candidate = tag.or_else(|| provider.and(route.default_model()));
            let project_selection = if candidate.is_none() && reasoning.is_some() {
                self.store
                    .selection()?
                    .projects
                    .into_iter()
                    .find(|selected| {
                        selected.id == project
                            && selected
                                .model_binding
                                .as_deref()
                                .map_or(route.legacy_unbound_model(), |bound| {
                                    bound == route.binding()
                                })
                    })
            } else {
                None
            };
            let model =
                candidate.or_else(|| project_selection.as_ref().and_then(|p| p.model.as_deref()));
            let tools = if let Some(model) = model {
                let caps = route.model_capabilities(model).await?;
                if reasoning.is_some_and(|level| {
                    !caps
                        .reasoning_efforts()
                        .iter()
                        .any(|effort| effort.as_str() == level)
                }) {
                    return Err(EngineError::new(
                        "unsupported_reasoning_level",
                        "Choose a reasoning level supported by this model.",
                    ));
                }
                caps.model_tools_verified()
            } else if reasoning.is_some() {
                return Err(EngineError::new(
                    "no_model",
                    "Select a model before choosing a bot's reasoning level.",
                ));
            } else {
                false
            };
            Some((route, tools))
        } else {
            None
        };
        let _edit = self.provider_edit()?;
        let model = if let Some((route, tools)) = &resolved {
            self.require_route(route, provider.is_some())?;
            tag.map(|tag| (tag, *tools))
        } else {
            None
        };
        let settings = (provider, reasoning);
        if let Some((bot, revision)) = existing {
            self.store.revise_bot_with_route(
                project,
                bot,
                revision,
                draft,
                model,
                edits_route.then_some(settings),
            )
        } else {
            self.store.create_bot_with_route(
                project,
                &Uuid::new_v4().to_string(),
                draft,
                model,
                settings,
            )
        }
    }

    pub(super) fn resolve_bot_route(
        &self,
        project: &str,
        session: &str,
        bot: Option<&BotProfile>,
        lead: Option<&ResolvedBotRoute>,
    ) -> Result<ResolvedBotRoute> {
        let profile_id = bot.and_then(|bot| bot.provider_profile_id.as_deref());
        let override_model = bot.and_then(|bot| bot.model.as_deref());
        let override_tools = bot.is_some_and(|bot| bot.model_tools);
        let inherited = lead.filter(|_| profile_id.is_none());
        let (route, explicit) = match inherited {
            Some(lead) => (lead.route.clone(), lead.explicit),
            None => (self.provider(profile_id)?, profile_id.is_some()),
        };
        let mut project_selection = None;
        let mut selected = if let Some(lead) = inherited {
            let model = override_model.unwrap_or(&lead.selected.model);
            if !route.legacy_unbound_model() {
                require_approved_bot_model(&lead.selected.model, model)?;
            }
            BoundModel {
                model: model.to_owned(),
                tools: if override_model.is_some() {
                    override_tools
                } else {
                    lead.selected.tools
                },
                reasoning_level: (model == lead.selected.model)
                    .then_some(lead.selected.reasoning_level.as_ref())
                    .flatten()
                    .cloned(),
            }
        } else if let Some(model) = override_model
            .filter(|_| explicit || route.legacy_unbound_model())
            .or_else(|| profile_id.and(route.default_model()))
        {
            BoundModel {
                model: model.to_owned(),
                tools: override_model.is_none() || override_tools,
                reasoning_level: (Some(model) == route.default_model())
                    .then_some(route.default_reasoning_level())
                    .flatten()
                    .map(str::to_owned),
            }
        } else {
            let approved = self.session_model(&route, project, session)?;
            if let Some(model) = override_model {
                require_approved_bot_model(&approved.model, model)?;
            }
            let selected = BoundModel {
                model: approved.model.clone(),
                tools: if override_model.is_some() {
                    override_tools
                } else {
                    approved.tools
                },
                reasoning_level: approved.reasoning_level.clone(),
            };
            project_selection = Some(approved);
            selected
        };
        if let Some(effort) = bot.and_then(|bot| bot.reasoning_level.as_ref()) {
            selected.reasoning_level = Some(effort.clone());
        }
        Ok(ResolvedBotRoute {
            route,
            selected,
            explicit,
            project_selection,
        })
    }

    pub(super) fn reserve_bot_routes<'a>(
        self: &Arc<Self>,
        project: &str,
        session: &str,
        slots: usize,
        routes: impl IntoIterator<Item = &'a ResolvedBotRoute>,
    ) -> Result<Reservation> {
        let _edit = self.provider_edit()?;
        let mut profiles = Vec::new();
        for resolved in routes {
            self.require_route(&resolved.route, resolved.explicit)?;
            if let Some(expected) = &resolved.project_selection {
                self.require_project_model(&resolved.route, project, session, expected)?;
            }
            if let Some(id) = resolved
                .route
                .profile_id()
                .filter(|id| !profiles.contains(id))
            {
                profiles.push(id);
            }
        }
        self.reserve_slots_for_providers(session, slots, profiles)
    }

    pub(super) async fn send_bot(
        self: &Arc<Self>,
        project: String,
        session: String,
        bot: String,
        revision: i64,
        prompt: String,
        emit: impl FnMut(&str, &Event) + Send + 'static,
    ) -> Result<Started> {
        self.store
            .require_session_lead(&project, &session, Some(&bot))?;
        let profile = self.store.bot(&project, &bot)?;
        if profile.revision != revision {
            return Err(EngineError::new(
                "bot_revision_changed",
                "The bot profile has changed.",
            ));
        }
        if !profile.enabled {
            return Err(EngineError::new("bot_disabled", "The bot is disabled."));
        }
        if prompt.trim().is_empty() || prompt.len() > 16 * 1024 || prompt.contains('\0') {
            return Err(EngineError::new(
                "invalid_input",
                "Choose a nonempty prompt within 16 KiB.",
            ));
        }
        let mut resolved = self.resolve_bot_route(&project, &session, Some(&profile), None)?;
        resolved.prepare().await?;
        let limits = Limits {
            max_rounds: 4,
            max_context_bytes: 256 * 1024,
            max_output_bytes: 128 * 1024,
            timeout: Duration::from_secs(120),
            max_tokens: Some(16_384),
            tools_enabled: resolved.selected.tools,
        };
        let reservation = self.reserve_bot_routes(&project, &session, 1, [&resolved])?;
        let task = Uuid::new_v4().to_string();
        self.store.dispatch_bot_revision(
            BotDispatch {
                project: &project,
                session: &session,
                bot: &bot,
                task: &task,
                body: &prompt,
                source_run: None,
            },
            Some(revision),
        )?;
        self.start_run(
            project,
            reservation,
            RunSpec {
                route: resolved.route,
                model: resolved.selected.model,
                limits,
                target: RunTarget::Bot { task },
            },
            emit,
        )
        .await
    }
}

fn require_approved_bot_model(approved: &str, model: &str) -> Result<()> {
    if approved != model {
        return Err(EngineError::new(
            "model_binding_changed",
            "Select this model for the project or choose the bot's provider profile.",
        ));
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn native_bot_list(app: AppHandle, project_id: String) -> Result<Vec<BotProfile>> {
    let host = host(&app)?;
    host.store.ensure_default_team(&project_id)?;
    host.store.bots(&project_id)
}

#[tauri::command]
pub(crate) async fn native_bot_create(
    app: AppHandle,
    project_id: String,
    draft: ProfileInput,
) -> Result<BotProfile> {
    host(&app)?.save_bot(&project_id, None, draft).await
}

#[tauri::command]
pub(crate) async fn native_bot_configure(
    app: AppHandle,
    project_id: String,
    bot_id: String,
    revision: i64,
    draft: ProfileInput,
) -> Result<BotProfile> {
    host(&app)?
        .save_bot(&project_id, Some((&bot_id, revision)), draft)
        .await
}

#[tauri::command]
pub(crate) async fn native_bot_send(
    app: AppHandle,
    project_id: String,
    session_id: String,
    bot_id: String,
    revision: i64,
    prompt: String,
) -> Result<Started> {
    host(&app)?
        .send_bot(
            project_id,
            session_id,
            bot_id,
            revision,
            prompt,
            emit_to_native(app),
        )
        .await
}

#[tauri::command]
pub(crate) async fn native_bot_delete(
    app: AppHandle,
    project_id: String,
    bot_id: String,
    revision: i64,
) -> Result<()> {
    host(&app)?.store.retire_bot(&project_id, &bot_id, revision)
}

#[tauri::command]
pub(crate) async fn native_bot_open_session(
    app: AppHandle,
    project_id: String,
    bot_id: String,
    revision: i64,
) -> Result<super::Snapshot> {
    let owner = host(&app)?;
    let selection = owner.store.open_bot_session(
        &project_id,
        &bot_id,
        revision,
        &Uuid::new_v4().to_string(),
    )?;
    owner.snapshot(selection)
}
