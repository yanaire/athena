use super::{emit_to_native, host, NativeHost, Result, RunSpec, RunTarget, Started};
use athena_core::{EngineError, Event};
use athena_runtime::Limits;
use athena_storage::{BotDispatch, BotDraft, BotProfile};
use serde::Deserialize;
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

impl NativeHost {
    pub(super) async fn save_bot(
        &self,
        project: &str,
        existing: Option<(&str, i64)>,
        profile: ProfileInput,
    ) -> Result<BotProfile> {
        self.store.require_project(project)?;
        let draft = profile.draft()?;
        let route = match profile.model.as_deref() {
            Some(tag) => {
                let route = self.active_provider()?;
                let tools = route.model_tools(tag).await?;
                Some((route, tag, tools))
            }
            None => None,
        };
        let _edit = self.provider_edit()?;
        let model = if let Some((provider, tag, tools)) = &route {
            self.require_active_provider(provider)?;
            Some((*tag, *tools))
        } else {
            None
        };
        if let Some((bot, revision)) = existing {
            self.store
                .revise_bot_with_model(project, bot, revision, draft, model)
        } else {
            self.store
                .create_bot_with_model(project, &Uuid::new_v4().to_string(), draft, model)
        }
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
        let mut route = self.active_provider()?;
        let project_bound = !route.legacy_unbound_model() || profile.model.is_none();
        let selected = self.bot_model(
            &route,
            &project,
            &session,
            profile.model,
            profile.model_tools,
        )?;
        let tools_enabled = route.model_tools(&selected.model).await? && selected.tools;
        route.prepare_model(&selected).await?;
        let limits = Limits {
            max_rounds: 4,
            max_context_bytes: 256 * 1024,
            max_output_bytes: 128 * 1024,
            timeout: Duration::from_secs(120),
            max_tokens: Some(16_384),
            tools_enabled,
        };
        let reservation = self.reserve_for_provider(
            &route,
            &session,
            1,
            project_bound.then_some((&project, &selected)),
        )?;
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
                route,
                model: selected.model,
                limits,
                target: RunTarget::Bot { task },
            },
            emit,
        )
        .await
    }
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
