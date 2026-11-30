use super::{host, Result};
use athena_storage::knowledge::{Knowledge, KnowledgeChange};
use tauri::AppHandle;

#[tauri::command]
pub(crate) async fn native_knowledge_read(
    app: AppHandle,
    project_id: String,
    session_id: String,
    bot_id: Option<String>,
) -> Result<Knowledge> {
    host(&app)?
        .store
        .knowledge(&project_id, &session_id, bot_id.as_deref())
}

#[tauri::command]
pub(crate) async fn native_knowledge_write(
    app: AppHandle,
    project_id: String,
    session_id: String,
    bot_id: Option<String>,
    change: KnowledgeChange,
) -> Result<Knowledge> {
    host(&app)?
        .store
        .change_knowledge(&project_id, &session_id, bot_id.as_deref(), change)
}
