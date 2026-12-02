//! The renderer supplies project-local identifiers. Only the native picker supplies paths.
use super::{host, unavailable, NativeHost, Result};
use athena_core::EngineError;
use athena_storage::{
    nifti_brick::BrickVolume,
    signal_tile::{self, Bucket, PositionedViewport, SampleFormat},
    BlobRef, DatasetEntry, DesktopStore, ScientificBlobStore, StoreQuota,
};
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
    tiles: Mutex<Option<ScientificBlobStore>>,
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

fn cached_store(
    cache: &Mutex<Option<ScientificBlobStore>>,
    native: &NativeHost,
    directory: &str,
) -> Result<ScientificBlobStore> {
    let mut cached = cache.lock().map_err(|_| unavailable())?;
    if let Some(store) = cached.as_ref() {
        return Ok(store.clone());
    }
    let root = native.migration_backups.with_file_name(directory);
    let store = ScientificBlobStore::open_with_helper(
        &root,
        QUOTA,
        native.windows_storage_helper.as_deref(),
    )?;
    *cached = Some(store.clone());
    Ok(store)
}

struct ProjectBlobs<'a> {
    native: &'a NativeHost,
    state: &'a BlobState,
    store: ScientificBlobStore,
    project: &'a str,
}

fn in_project<T>(
    native: &NativeHost,
    state: &BlobState,
    project: &str,
    work: impl FnOnce(&ProjectBlobs<'_>) -> Result<T>,
) -> Result<T> {
    selected(&native.store, project)?;
    let store = cached_store(&state.storage, native, "scientific-blobs")?;
    selected(&native.store, project)?;
    let result = work(&ProjectBlobs {
        native,
        state,
        store,
        project,
    })?;
    selected(&native.store, project)?;
    Ok(result)
}

async fn scoped<T: Send + 'static>(
    app: AppHandle,
    project: String,
    work: impl FnOnce(&ProjectBlobs<'_>) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let native = host(&app)?;
        in_project(&native, &state(&app), &project, work)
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
    scoped(app, project_id, move |scope| {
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
        scope
            .store
            .import(
                scope.project,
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
    scoped(app, project_id, move |scope| {
        scope
            .store
            .registry()
            .register(scope.project, &dataset_id, &sha256)
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_metadata(
    app: AppHandle,
    project_id: String,
    sha256: String,
) -> Result<BlobRef> {
    scoped(app, project_id, move |scope| {
        scope.store.metadata(scope.project, &sha256)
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
    scoped(app, project_id, move |scope| {
        let bytes = match &operation {
            Some(op) => scope.store.read_range_cancellable(
                scope.project,
                &sha256,
                offset,
                length,
                &op.cancelled,
            )?,
            None => scope
                .store
                .read_range(scope.project, &sha256, offset, length)?,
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
    scoped(app, project_id, |scope| {
        Ok(QuotaStatus {
            used_bytes: scope.store.project_bytes(scope.project)?,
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
    scoped(app, project_id, move |scope| {
        let fallback = AtomicBool::new(false);
        let cancel = operation
            .as_ref()
            .map_or(&fallback, |op| op.cancelled.as_ref());
        scope.store.verify(scope.project, &sha256, cancel)?;
        scope.store.metadata(scope.project, &sha256)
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
    scoped(app, project_id, move |scope| {
        scope
            .store
            .registry()
            .get(scope.project, &dataset_id, version)
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct SignalChannel {
    name: String,
    buckets: Vec<Bucket>,
}

#[derive(Serialize)]
pub(crate) struct SignalViewport {
    source: &'static str,
    start_frame: u64,
    end_frame: u64,
    bins: usize,
    channels: Vec<SignalChannel>,
}

fn signal_viewport(
    scope: &ProjectBlobs<'_>,
    sha256: &str,
    channels: Vec<String>,
    start_frame: u64,
    end_frame: u64,
    max_bins: u32,
    dtype: Option<&str>,
) -> Result<SignalViewport> {
    if !(1..=64).contains(&channels.len())
        || !(1..=2048).contains(&max_bins)
        || channels
            .iter()
            .any(|name| name.trim().is_empty() || name.chars().count() > 128)
    {
        return Err(invalid());
    }
    let format = match dtype.unwrap_or("f32") {
        "f32" | "float32" | "float32le" => SampleFormat::F32,
        "i16" | "int16" | "int16le" => SampleFormat::I16,
        _ => return Err(invalid()),
    };
    let view = PositionedViewport {
        source_sha: sha256,
        format,
        channels: channels.len() as u8,
        frames: start_frame..end_frame,
        pixels: max_bins,
    };
    let tiles = cached_store(&scope.state.tiles, scope.native, "signal-tiles")?;
    let mut channels: Vec<_> = channels
        .into_iter()
        .map(|name| SignalChannel {
            name,
            buckets: Vec::new(),
        })
        .collect();
    signal_tile::positioned_viewport(
        &scope.store,
        &tiles,
        scope.project,
        view,
        &AtomicBool::new(false),
        |index, bucket| channels[index].buckets.push(bucket),
    )?;
    Ok(SignalViewport {
        source: "pyramid",
        start_frame,
        end_frame,
        bins: channels[0].buckets.len(),
        channels,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn native_blob_signal_viewport(
    app: AppHandle,
    project_id: String,
    sha256: String,
    channels: Vec<String>,
    start_frame: u64,
    end_frame: u64,
    max_bins: u32,
    dtype: Option<String>,
) -> Result<SignalViewport> {
    scoped(app, project_id, move |scope| {
        signal_viewport(
            scope,
            &sha256,
            channels,
            start_frame,
            end_frame,
            max_bins,
            dtype.as_deref(),
        )
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct NiftiSlice {
    axis: String,
    index: u32,
    dims: [usize; 3],
    width: usize,
    height: usize,
    min: Option<f32>,
    max: Option<f32>,
    bricks_read: usize,
    manifest_sha256: String,
    values: Vec<f32>,
}

fn nifti_slice(
    scope: &ProjectBlobs<'_>,
    sha256: &str,
    axis: String,
    index: u32,
) -> Result<NiftiSlice> {
    let slice = match axis.as_str() {
        "axial" => BrickVolume::slice_axial,
        "coronal" => BrickVolume::slice_coronal,
        "sagittal" => BrickVolume::slice_sagittal,
        _ => return Err(invalid()),
    };
    let source = scope.store.metadata(scope.project, sha256)?;
    let dir = scope
        .native
        .migration_backups
        .with_file_name("nifti-bricks");
    let (mut volume, receipt) = BrickVolume::open_or_build(
        &scope.store,
        scope.project,
        &source,
        &dir,
        scope.native.windows_storage_helper.as_deref(),
    )?;
    let dims = volume.header().ras_dims();
    // BrickVolume validates every plane against its 4 Mi-voxel limit before allocation.
    let plane = slice(&mut volume, index as usize)?;
    Ok(NiftiSlice {
        axis,
        index,
        dims,
        width: plane.width,
        height: plane.height,
        min: plane.range.map(|r| r[0]),
        max: plane.range.map(|r| r[1]),
        bricks_read: plane.bricks_read,
        manifest_sha256: format!(
            "{:x}",
            sha2::digest::Output::<sha2::Sha256>::from(receipt.manifest_sha256)
        ),
        values: plane.pixels,
    })
}

#[tauri::command]
pub(crate) async fn native_blob_nifti_slice(
    app: AppHandle,
    project_id: String,
    sha256: String,
    axis: String,
    index: u32,
) -> Result<NiftiSlice> {
    scoped(app, project_id, move |scope| {
        nifti_slice(scope, &sha256, axis, index)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(bytes: &[u8]) -> (tempfile::TempDir, Arc<NativeHost>, BlobState, String) {
        let dir = tempfile::tempdir().unwrap();
        let native = NativeHost::with_launcher(
            &dir.path().join("private/workspace.sqlite"),
            crate::native::test_storage_helper(),
            Err(unavailable()),
        )
        .unwrap();
        native.store.create_project("study", "Study").unwrap();
        native.store.create_project("other", "Other").unwrap();
        native.store.select_project("study").unwrap();
        let state = BlobState::default();
        let blob = in_project(&native, &state, "study", |scope| {
            scope.store.import(
                scope.project,
                "application/octet-stream",
                bytes,
                &AtomicBool::new(false),
            )
        })
        .unwrap();
        (dir, native, state, blob.sha256)
    }

    #[test]
    fn signal_viewport_preserves_exact_spikes_and_project_scope() {
        let mut samples = vec![[0f32, 1.0]; 1024];
        samples[0][0] = 300.; // Outside the clipped request.
        samples[202][0] = 17.;
        samples[203][0] = -19.;
        samples[507][1] = -3.;
        samples[508][1] = 23.;
        let bytes: Vec<_> = samples
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect();
        let (_dir, native, state, sha) = fixture(&bytes);
        let query = |scope: &ProjectBlobs<'_>| {
            signal_viewport(scope, &sha, vec!["A".into(), "B".into()], 1, 1024, 2, None)
        };
        let plot = in_project(&native, &state, "study", query).unwrap();
        assert_eq!(plot.bins, 2);
        for (channel, (min, max, min_at, max_at)) in plot
            .channels
            .iter()
            .zip([(-19., 17., 203, 202), (-3., 23., 507, 508)])
        {
            let b = channel.buckets[0];
            assert_eq!(
                (b.min, b.max, b.min_at, b.max_at),
                (min, max, min_at, max_at)
            );
        }
        let switched = in_project(&native, &state, "study", |scope| {
            let result = query(scope)?;
            native.store.select_project("other")?;
            Ok(result)
        });
        assert_eq!(switched.err().unwrap().code, "blob_project_changed");
        assert_eq!(
            in_project(&native, &state, "other", query)
                .err()
                .unwrap()
                .code,
            "blob_not_found"
        );
    }

    #[test]
    fn nifti_slice_returns_three_exact_planes_and_rejects_foreign_projects() {
        let mut bytes = vec![0; 352];
        bytes[..4].copy_from_slice(&348i32.to_le_bytes());
        for (offset, v) in [(40, 3i16), (42, 2), (44, 3), (46, 4), (70, 4), (72, 16)] {
            bytes[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
        }
        for offset in [80, 84, 88] {
            bytes[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
        }
        bytes[108..112].copy_from_slice(&352f32.to_le_bytes());
        bytes[344..348].copy_from_slice(b"n+1\0");
        bytes.extend((0i16..24).flat_map(i16::to_le_bytes));
        let (_dir, native, state, sha) = fixture(&bytes);
        let mut digest = None;
        for (axis, width, height, values) in [
            ("axial", 2, 3, vec![6., 7., 8., 9., 10., 11.]),
            ("coronal", 2, 4, vec![2., 3., 8., 9., 14., 15., 20., 21.]),
            (
                "sagittal",
                3,
                4,
                vec![1., 3., 5., 7., 9., 11., 13., 15., 17., 19., 21., 23.],
            ),
        ] {
            let slice = in_project(&native, &state, "study", |scope| {
                nifti_slice(scope, &sha, axis.into(), 1)
            })
            .unwrap();
            assert_eq!(slice.dims, [2, 3, 4]);
            assert_eq!((slice.width, slice.height), (width, height));
            assert_eq!(slice.values, values);
            assert_eq!(
                (slice.min, slice.max),
                (values.first().copied(), values.last().copied())
            );
            assert_eq!(slice.bricks_read, 1);
            assert_eq!(slice.manifest_sha256.len(), 64);
            assert_eq!(
                digest.get_or_insert(slice.manifest_sha256.clone()),
                &slice.manifest_sha256
            );
        }
        native.store.select_project("other").unwrap();
        let query = |scope: &ProjectBlobs<'_>| nifti_slice(scope, &sha, "axial".into(), 0);
        assert_eq!(
            in_project(&native, &state, "study", query)
                .err()
                .unwrap()
                .code,
            "blob_project_changed"
        );
        assert_eq!(
            in_project(&native, &state, "other", query)
                .err()
                .unwrap()
                .code,
            "blob_not_found"
        );
    }
}
