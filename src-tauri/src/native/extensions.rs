use super::{host, Result};
use athena_storage::extensions::{ExtensionChange, ExtensionSnapshot};
use serde::Deserialize;
use serde_json::Value;
use tauri::AppHandle;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Change {
    Install { manifest: Value },
    PluginEnabled { plugin_id: String, enabled: bool },
    SkillEnabled { skill_id: String, enabled: bool },
    Remove { plugin_id: String },
}

#[tauri::command]
pub(crate) async fn native_extension_snapshot(
    app: AppHandle,
    project_id: String,
) -> Result<ExtensionSnapshot> {
    host(&app)?.store.extension_snapshot(&project_id)
}

#[tauri::command]
pub(crate) async fn native_extension_change(
    app: AppHandle,
    project_id: String,
    expected_revision: u64,
    change: Change,
) -> Result<ExtensionSnapshot> {
    let host = host(&app)?;
    let manifest;
    let change = match &change {
        Change::Install { manifest: input } => {
            manifest = input.to_string();
            ExtensionChange::Install(&manifest)
        }
        Change::PluginEnabled { plugin_id, enabled } => ExtensionChange::PluginEnabled {
            id: plugin_id,
            enabled: *enabled,
        },
        Change::SkillEnabled { skill_id, enabled } => ExtensionChange::SkillEnabled {
            id: skill_id,
            enabled: *enabled,
        },
        Change::Remove { plugin_id } => ExtensionChange::Remove(plugin_id),
    };
    host.store
        .change_extensions(&project_id, change, Some(expected_revision))
}
