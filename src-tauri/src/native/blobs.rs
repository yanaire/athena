//! The renderer supplies project-local identifiers. Only the native picker supplies paths.
use super::{host, unavailable, NativeHost, Result};
use athena_core::EngineError;
use athena_storage::{BlobRef, DatasetEntry, DesktopStore, ScientificBlobStore, StoreQuota};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::File,
    path::{Component, Path},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{ipc::Response, AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

const QUOTA: StoreQuota = StoreQuota {
    per_project_bytes: None,
    store_bytes: None,
};

fn invalid() -> EngineError {
    EngineError::new("invalid_blob_request", "Invalid scientific blob request.")
}

fn identifier(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid());
    }
    Ok(())
}

fn selected(store: &DesktopStore, project: &str) -> Result<()> {
    identifier(project)?;
    if store.selection()?.selected_project_id.as_deref() != Some(project) {
        return Err(EngineError::new(
            "blob_project_changed",
            "Open the selected dataset's project.",
        ));
    }
    Ok(())
}

type Operations = Arc<Mutex<HashMap<(String, String), Arc<AtomicBool>>>>;

#[derive(Default)]
struct BlobState {
    storage: Mutex<Option<ScientificBlobStore>>,
    operations: Operations,
}

fn state(app: &AppHandle) -> tauri::State<'_, BlobState> {
    if app.try_state::<BlobState>().is_none() {
        app.manage(BlobState::default());
    }
    app.state()
}

struct Operation {
    operations: Operations,
    key: (String, String),
    cancelled: Arc<AtomicBool>,
}

impl Operation {
    fn begin(app: &AppHandle, project: &str, id: String) -> Result<Self> {
        identifier(&id)?;
        let operations = Arc::clone(&state(app).operations);
        let key = (project.to_owned(), id);
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut map = operations.lock().map_err(|_| unavailable())?;
            if map.contains_key(&key) {
                return Err(EngineError::new(
                    "blob_operation_active",
                    "Operation ID is already active.",
                ));
            }
            map.insert(key.clone(), Arc::clone(&cancelled));
        }
        Ok(Self {
            operations,
            key,
            cancelled,
        })
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        if let Ok(mut map) = self.operations.lock() {
            map.remove(&self.key);
        }
    }
}

fn storage(app: &AppHandle, native: &NativeHost) -> Result<ScientificBlobStore> {
    let state = state(app);
    let mut cached = state.storage.lock().map_err(|_| unavailable())?;
    if let Some(store) = cached.as_ref() {
        return Ok(store.clone());
    }
    let root = native.migration_backups.with_file_name("scientific-blobs");
    let store = ScientificBlobStore::open(&root, QUOTA)?;
    *cached = Some(store.clone());
    Ok(store)
}

// Check again on completion, before exposing bytes or metadata after a project switch.
async fn scoped<T: Send + 'static>(
    app: AppHandle,
    project: String,
    work: impl FnOnce(&ScientificBlobStore, &str) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let native = host(&app)?;
        selected(&native.store, &project)?;
        let store = storage(&app, &native)?;
        selected(&native.store, &project)?;
        let result = work(&store, &project)?;
        selected(&native.store, &project)?;
        Ok(result)
    })
    .await
    .map_err(|_| unavailable())?
}

fn open_picked_file(path: &Path) -> Result<File> {
    if !path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
        || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
    {
        return Err(invalid());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|_| invalid())?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(invalid());
    }
    Ok(file)
}

#[tauri::command]
pub(crate) async fn native_blob_import_stream(
    app: AppHandle,
    project_id: String,
    operation_id: String,
) -> Result<Option<BlobRef>> {
    selected(&host(&app)?.store, &project_id)?;
    let operation = Operation::begin(&app, &project_id, operation_id)?;
    let (send, receive) = tokio::sync::oneshot::channel();
    let dialog = app.dialog().file().set_title("Import scientific data");
    #[cfg(not(target_os = "macos"))]
    let dialog = dialog.set_parent(
        &app.get_webview_window(super::WINDOW)
            .ok_or_else(unavailable)?,
    );
    dialog.pick_file(move |file| {
        let _ = send.send(file);
    });
    let file = receive.await.map_err(|_| unavailable())?;
    selected(&host(&app)?.store, &project_id)?;
    let Some(file) = file else {
        return Ok(None);
    };
    let path = file.into_path().map_err(|_| invalid())?;
    scoped(app, project_id, move |store, project| {
        let media = match path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("csv") => "text/csv",
            Some("edf") => "application/edf",
            _ => "application/octet-stream",
        };
        store
            .import(
                project,
                media,
                open_picked_file(&path)?,
                &operation.cancelled,
            )
            .map(Some)
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_register_dataset(
    app: AppHandle,
    project_id: String,
    dataset_id: String,
    sha256: String,
) -> Result<DatasetEntry> {
    scoped(app, project_id, move |store, project| {
        store.registry().register(project, &dataset_id, &sha256)
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_metadata(
    app: AppHandle,
    project_id: String,
    sha256: String,
) -> Result<BlobRef> {
    scoped(app, project_id, move |store, project| {
        store.metadata(project, &sha256)
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_read_range(
    app: AppHandle,
    project_id: String,
    sha256: String,
    offset: u64,
    length: usize,
    operation_id: Option<String>,
) -> Result<Response> {
    selected(&host(&app)?.store, &project_id)?;
    let operation = operation_id
        .map(|id| Operation::begin(&app, &project_id, id))
        .transpose()?;
    scoped(app, project_id, move |store, project| {
        let bytes = match &operation {
            Some(op) => {
                store.read_range_cancellable(project, &sha256, offset, length, &op.cancelled)?
            }
            None => store.read_range(project, &sha256, offset, length)?,
        };
        Ok(Response::new(bytes))
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_cancel(
    app: AppHandle,
    project_id: String,
    operation_id: String,
) -> Result<bool> {
    selected(&host(&app)?.store, &project_id)?;
    identifier(&operation_id)?;
    let state = state(&app);
    let operations = state.operations.lock().map_err(|_| unavailable())?;
    if let Some(cancel) = operations.get(&(project_id, operation_id)) {
        cancel.store(true, Ordering::Release);
        return Ok(true);
    }
    Ok(false)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuotaStatus {
    used_bytes: u64,
    project_limit_bytes: Option<u64>,
    store_limit_bytes: Option<u64>,
}

#[tauri::command]
pub(crate) async fn native_blob_quota_status(
    app: AppHandle,
    project_id: String,
) -> Result<QuotaStatus> {
    scoped(app, project_id, |store, project| {
        Ok(QuotaStatus {
            used_bytes: store.project_bytes(project)?,
            project_limit_bytes: QUOTA.per_project_bytes,
            store_limit_bytes: QUOTA.store_bytes,
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_verify_integrity(
    app: AppHandle,
    project_id: String,
    sha256: String,
    operation_id: Option<String>,
) -> Result<BlobRef> {
    selected(&host(&app)?.store, &project_id)?;
    let operation = operation_id
        .map(|id| Operation::begin(&app, &project_id, id))
        .transpose()?;
    scoped(app, project_id, move |store, project| {
        let fallback = AtomicBool::new(false);
        let cancel = operation
            .as_ref()
            .map_or(&fallback, |op| op.cancelled.as_ref());
        store.verify(project, &sha256, cancel)?;
        store.metadata(project, &sha256)
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_resolve_version(
    app: AppHandle,
    project_id: String,
    dataset_id: String,
    version: i64,
) -> Result<DatasetEntry> {
    scoped(app, project_id, move |store, project| {
        store.registry().get(project, &dataset_id, version)
    })
    .await
}
