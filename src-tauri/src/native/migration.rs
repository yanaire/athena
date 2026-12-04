use super::{host, Result, Selection};
use athena_core::EngineError;
use athena_storage::migration::{
    detect_legacy_workspace, execute_workspace_migration, list_legacy_archive, migration_status,
    plan_workspace_migration, rollback_workspace_migration, LegacyArchivePage,
    LegacyWorkspaceDetection, MigrationStatusSummary, WorkspaceMigrationPlan,
    WorkspaceMigrationReceipt,
};
use serde::Serialize;
use std::{env, path::PathBuf};
use tauri::{AppHandle, Manager};

const ARCHIVE_DEFAULT_LIMIT: usize = 25;

#[derive(Serialize)]
pub(crate) struct MigrationChange {
    #[serde(flatten)]
    receipt: WorkspaceMigrationReceipt,
    selection: Selection,
}

#[derive(Serialize)]
pub(crate) struct MigrationStatus {
    #[serde(flatten)]
    summary: MigrationStatusSummary,
    legacy_archive: Option<LegacyArchivePage>,
}

fn source_directory(app: &AppHandle, source_dir: Option<PathBuf>) -> Result<PathBuf> {
    let path = match source_dir.or_else(|| {
        env::var_os("ATHENA_LEGACY_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }) {
        Some(path) => path,
        None => app
            .path()
            .home_dir()
            .map_err(|_| migration_error("The home directory is unavailable."))?
            .join(".athena/workspace"),
    };
    if !path.is_absolute() {
        return Err(migration_error(
            "The legacy workspace directory must be an absolute path.",
        ));
    }
    Ok(path)
}

fn migration_error(message: &'static str) -> EngineError {
    EngineError::new("workspace_migration_failed", message)
}

async fn run_migration<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| migration_error("The workspace migration worker stopped."))?
}

#[tauri::command]
pub(crate) async fn native_migration_detect(
    app: AppHandle,
    source_dir: Option<PathBuf>,
) -> Result<LegacyWorkspaceDetection> {
    let source = source_directory(&app, source_dir)?;
    run_migration(move || detect_legacy_workspace(&source)).await
}

#[tauri::command]
pub(crate) async fn native_migration_plan(
    app: AppHandle,
    source_dir: Option<PathBuf>,
) -> Result<WorkspaceMigrationPlan> {
    let source = source_directory(&app, source_dir)?;
    run_migration(move || plan_workspace_migration(&source)).await
}

#[tauri::command]
pub(crate) async fn native_migration_execute(
    app: AppHandle,
    source_dir: Option<PathBuf>,
    plan_sha256: String,
    approve: bool,
) -> Result<MigrationChange> {
    let source = source_directory(&app, source_dir)?;
    let owner = host(&app)?;
    run_migration(move || {
        let (receipt, selection) = owner.notebook_kernels.change_selection(|| {
            let receipt = execute_workspace_migration(
                &owner.store,
                &source,
                &owner.migration_backups,
                &plan_sha256,
                approve,
            )?;
            Ok((receipt, owner.store.selection()?))
        })?;
        Ok(MigrationChange {
            receipt,
            selection: owner.snapshot(selection)?.selection,
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_migration_status(
    app: AppHandle,
    migration_id: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<MigrationStatus> {
    let owner = host(&app)?;
    run_migration(move || {
        let summary = migration_status(&owner.store)?;
        let migration_id = migration_id
            .as_deref()
            .or_else(|| summary.runs.first().map(|run| run.migration_id.as_str()));
        let legacy_archive = migration_id
            .map(|id| {
                list_legacy_archive(
                    &owner.store,
                    id,
                    offset.unwrap_or(0),
                    limit.unwrap_or(ARCHIVE_DEFAULT_LIMIT),
                )
            })
            .transpose()?;
        Ok(MigrationStatus {
            summary,
            legacy_archive,
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_migration_rollback(
    app: AppHandle,
    migration_id: String,
    approve: bool,
) -> Result<MigrationChange> {
    let owner = host(&app)?;
    run_migration(move || {
        let (receipt, selection) = owner.notebook_kernels.change_selection(|| {
            let receipt = rollback_workspace_migration(&owner.store, &migration_id, approve)?;
            Ok((receipt, owner.store.selection()?))
        })?;
        Ok(MigrationChange {
            receipt,
            selection: owner.snapshot(selection)?.selection,
        })
    })
    .await
}
