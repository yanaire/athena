use super::{emit_to_native, host, NativeHost, Result, RunSpec, RunTarget, Started};
use athena_core::{EngineError, Event};
use athena_runtime::Limits;
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use tauri::AppHandle;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MemberInput {
    pub(super) bot_id: String,
    pub(super) revision: i64,
}

impl NativeHost {
    pub(super) async fn send_team(
        self: &Arc<Self>,
        project: String,
        session: String,
        prompt: String,
        members: Vec<MemberInput>,
        emit: impl FnMut(&str, &Event) + Send + 'static,
    ) -> Result<Started> {
        if prompt.trim().is_empty() || prompt.len() > 16 * 1024 {
            return Err(EngineError::new(
                "invalid_input",
                "Prompt is empty or exceeds the Team context budget.",
            ));
        }
        if !(1..=4).contains(&members.len()) || members.iter().any(|member| member.revision <= 0) {
            return Err(EngineError::new(
                "invalid_team",
                "Select one to four current Team members.",
            ));
        }
        let (model, advertised_tools) = self.store.session_model(&project, &session)?;
        if !advertised_tools || !self.model_tools(&model).await? {
            return Err(EngineError::new(
                "unsupported_capability",
                "Team requires a local Ollama model with tool support.",
            ));
        }
        let reservation = self.reserve_with_slots(&session, 2)?;
        self.start_run(
            project,
            reservation,
            RunSpec {
                model,
                limits: Limits {
                    max_tokens: Some(32_768),
                    timeout: Duration::from_secs(120),
                    ..Limits::default()
                },
                target: RunTarget::Team { prompt, members },
            },
            emit,
        )
        .await
    }
}

#[tauri::command]
pub(crate) async fn native_team_send(
    app: AppHandle,
    project_id: String,
    session_id: String,
    prompt: String,
    members: Vec<MemberInput>,
) -> Result<Started> {
    host(&app)?
        .send_team(project_id, session_id, prompt, members, emit_to_native(app))
        .await
}
