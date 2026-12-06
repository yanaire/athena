//! The renderer supplies project-local identifiers. Only the native picker supplies paths.
use super::{host, unavailable, NativeHost, Result};
use athena_core::EngineError;
use athena_storage::{
    dataset_registry::valid_recording_file_name,
    nifti_brick::{BrickVolume, Header, Slice},
    nifti_mip::{overview_4x, slab_mip, Axis, OVERVIEW_FACTOR},
    nifti_mpr::{oblique_mpr, ObliquePlane},
    signal_tile::{self, Bucket, PositionedViewport, SampleFormat},
    BlobRef, DatasetEntry, DatasetFormat, DesktopStore, ScientificBlobStore, StoreQuota,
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

pub(super) fn scientific_store(
    app: &AppHandle,
    native: &NativeHost,
) -> Result<ScientificBlobStore> {
    cached_store(&state(app).storage, native, "scientific-blobs")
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

fn picked_media_type(path: &Path) -> &'static str {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if name.ends_with(".nii") || name.ends_with(".nii.gz") {
        "application/x-nifti"
    } else if name.ends_with(".csv") {
        "text/csv"
    } else if name.ends_with(".edf") {
        "application/edf"
    } else {
        "application/octet-stream"
    }
}

#[derive(Serialize)]
pub(crate) struct ImportedBlob {
    #[serde(flatten)]
    blob: BlobRef,
    #[serde(rename = "fileName", skip_serializing_if = "Option::is_none")]
    file_name: Option<String>,
}

#[tauri::command]
pub(crate) async fn native_blob_import_stream(
    app: AppHandle,
    project_id: String,
    operation_id: String,
) -> Result<Option<ImportedBlob>> {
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
        let blob = scope.store.import(
            scope.project,
            picked_media_type(&path),
            open_picked_file(&path)?,
            &operation.cancelled,
        )?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| valid_recording_file_name(name))
            .map(str::to_owned);
        Ok(Some(ImportedBlob { blob, file_name }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_register_dataset(
    app: AppHandle,
    project_id: String,
    dataset_id: String,
    sha256: String,
    format: Option<DatasetFormat>,
) -> Result<DatasetEntry> {
    scoped(app, project_id, move |scope| {
        scope
            .store
            .registry()
            .register_with_format(scope.project, &dataset_id, &sha256, format)
    })
    .await
}

#[tauri::command]
pub(crate) async fn native_blob_list(
    app: AppHandle,
    project_id: String,
) -> Result<Vec<DatasetEntry>> {
    scoped(app, project_id, |scope| {
        scope.store.registry().list(scope.project)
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
#[serde(untagged)]
enum NiftiPosition {
    Slice {
        axis: String,
        index: u32,
    },
    Slab {
        axis: String,
        start: u32,
        thickness: u32,
    },
    Overview {
        axis: String,
        index: u32,
        source_dims: [usize; 3],
        factor: usize,
    },
    Oblique {
        mode: &'static str,
        origin: [f32; 3],
        u_axis: [f32; 3],
        v_axis: [f32; 3],
        step: f32,
    },
}

#[derive(Serialize)]
pub(crate) struct NiftiSlice {
    #[serde(flatten)]
    position: NiftiPosition,
    dims: [usize; 3],
    width: usize,
    height: usize,
    spacing: [f32; 2],
    min: Option<f32>,
    max: Option<f32>,
    bricks_read: usize,
    manifest_sha256: String,
    values: Vec<f32>,
}

fn nifti_axis(axis: &str) -> Result<Axis> {
    match axis {
        "axial" => Ok(Axis::Axial),
        "coronal" => Ok(Axis::Coronal),
        "sagittal" => Ok(Axis::Sagittal),
        _ => Err(invalid()),
    }
}

fn plane_spacing(header: &Header, axis: Axis) -> [f32; 2] {
    let [col, row, _] = axis.plane();
    let ras = header.ras_spacing();
    [ras[col], ras[row]]
}

fn open_nifti_volume(scope: &ProjectBlobs<'_>, sha256: &str) -> Result<(BrickVolume, String)> {
    let source = scope.store.metadata(scope.project, sha256)?;
    let dir = scope
        .native
        .migration_backups
        .with_file_name("nifti-bricks");
    let (volume, receipt) = BrickVolume::open_or_build(
        &scope.store,
        scope.project,
        &source,
        &dir,
        scope.native.windows_storage_helper.as_deref(),
    )?;
    let manifest_sha256 = format!(
        "{:x}",
        sha2::digest::Output::<sha2::Sha256>::from(receipt.manifest_sha256)
    );
    Ok((volume, manifest_sha256))
}

fn indexed_nifti_plane(
    position: NiftiPosition,
    dims: [usize; 3],
    spacing: [f32; 2],
    manifest_sha256: String,
    bricks_read: usize,
    plane: Slice,
) -> NiftiSlice {
    NiftiSlice {
        position,
        dims,
        width: plane.width,
        height: plane.height,
        spacing,
        min: plane.range.map(|r| r[0]),
        max: plane.range.map(|r| r[1]),
        bricks_read,
        manifest_sha256,
        values: plane.pixels,
    }
}

fn nifti_slice(
    scope: &ProjectBlobs<'_>,
    sha256: &str,
    axis: String,
    index: u32,
) -> Result<NiftiSlice> {
    let plane_axis = nifti_axis(&axis)?;
    let (volume, manifest_sha256) = open_nifti_volume(scope, sha256)?;
    let dims = volume.header().ras_dims();
    let plane = match plane_axis {
        Axis::Axial => volume.slice_axial(index as usize),
        Axis::Coronal => volume.slice_coronal(index as usize),
        Axis::Sagittal => volume.slice_sagittal(index as usize),
    }?;
    Ok(indexed_nifti_plane(
        NiftiPosition::Slice { axis, index },
        dims,
        plane_spacing(volume.header(), plane_axis),
        manifest_sha256,
        plane.bricks_read,
        plane,
    ))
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

fn nifti_mip_for_project(
    scope: &ProjectBlobs<'_>,
    sha256: &str,
    axis: String,
    start: u32,
    thickness: u32,
) -> Result<NiftiSlice> {
    let plane_axis = nifti_axis(&axis)?;
    if !(1..=64).contains(&thickness) {
        return Err(invalid());
    }
    let (volume, manifest_sha256) = open_nifti_volume(scope, sha256)?;
    let dims = volume.header().ras_dims();
    // The brick layout already bounds all three source planes before allocation.
    let mip = slab_mip(&volume, plane_axis, start as usize, thickness as usize)?;
    if mip.values.len() > 4_194_304 {
        return Err(invalid());
    }
    Ok(NiftiSlice {
        position: NiftiPosition::Slab {
            axis,
            start,
            thickness,
        },
        dims,
        width: mip.width,
        height: mip.height,
        spacing: plane_spacing(volume.header(), plane_axis),
        min: mip.finite_min,
        max: mip.finite_max,
        bricks_read: mip.bricks_read,
        manifest_sha256,
        values: mip.values,
    })
}

#[tauri::command]
pub(crate) async fn native_blob_nifti_mip(
    app: AppHandle,
    project_id: String,
    sha256: String,
    axis: String,
    start: u32,
    thickness: u32,
) -> Result<NiftiSlice> {
    scoped(app, project_id, move |scope| {
        nifti_mip_for_project(scope, &sha256, axis, start, thickness)
    })
    .await
}

fn nifti_overview_for_project(
    scope: &ProjectBlobs<'_>,
    sha256: &str,
    axis: String,
    index: u32,
) -> Result<NiftiSlice> {
    let plane_axis = nifti_axis(&axis)?;
    let (volume, manifest_sha256) = open_nifti_volume(scope, sha256)?;
    let source_dims = volume.header().ras_dims();
    let [_, _, fixed] = plane_axis.plane();
    // Reject an invalid coarse index before pooling the whole source.
    if index as usize >= source_dims[fixed].div_ceil(OVERVIEW_FACTOR) {
        return Err(invalid());
    }
    let overview = overview_4x(&volume)?;
    let plane = overview.slice(plane_axis, index as usize)?;
    Ok(indexed_nifti_plane(
        NiftiPosition::Overview {
            axis,
            index,
            source_dims,
            factor: OVERVIEW_FACTOR,
        },
        overview.dims,
        plane_spacing(volume.header(), plane_axis).map(|s| s * OVERVIEW_FACTOR as f32),
        manifest_sha256,
        overview.bricks_read,
        plane,
    ))
}

#[tauri::command]
pub(crate) async fn native_blob_nifti_overview(
    app: AppHandle,
    project_id: String,
    sha256: String,
    axis: String,
    index: u32,
) -> Result<NiftiSlice> {
    scoped(app, project_id, move |scope| {
        nifti_overview_for_project(scope, &sha256, axis, index)
    })
    .await
}

fn nifti_mpr_for_project(
    scope: &ProjectBlobs<'_>,
    sha256: &str,
    plane: ObliquePlane,
) -> Result<NiftiSlice> {
    if !(1..=1024).contains(&plane.width) || !(1..=1024).contains(&plane.height) {
        return Err(invalid());
    }
    let (volume, manifest_sha256) = open_nifti_volume(scope, sha256)?;
    let mpr = oblique_mpr(&volume, &plane)?;
    Ok(NiftiSlice {
        position: NiftiPosition::Oblique {
            mode: "oblique",
            origin: plane.origin,
            u_axis: plane.u_axis,
            v_axis: plane.v_axis,
            step: plane.step,
        },
        dims: volume.header().ras_dims(),
        width: mpr.width,
        height: mpr.height,
        spacing: mpr.spacing,
        min: mpr.finite_min,
        max: mpr.finite_max,
        bricks_read: mpr.bricks_read,
        manifest_sha256,
        values: mpr.values,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn native_blob_nifti_mpr(
    app: AppHandle,
    project_id: String,
    sha256: String,
    origin: [f32; 3],
    u_axis: [f32; 3],
    v_axis: [f32; 3],
    width: u32,
    height: u32,
    step: f32,
) -> Result<NiftiSlice> {
    scoped(app, project_id, move |scope| {
        let plane = ObliquePlane {
            origin,
            u_axis,
            v_axis,
            width: width as usize,
            height: height as usize,
            step,
        };
        nifti_mpr_for_project(scope, &sha256, plane)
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
    fn list_registered_editions_and_recording_formats_only_in_the_selected_project() {
        let (_dir, native, state, sha) = fixture(&[0; 24]);
        let format = DatasetFormat::Signal {
            modality: "EEG".into(),
            sampling_hz: 128.5,
            channels: vec!["F3".into(), "F4".into()],
            unit: None,
            file_name: None,
        };
        let editions = in_project(&native, &state, "study", |scope| {
            let registry = scope.store.registry();
            assert!(registry.list(scope.project)?.is_empty()); // An unregistered import.
            let old = registry.register(scope.project, "recording", &sha)?;
            let invalid_format = DatasetFormat::Signal {
                modality: "EEG".into(),
                sampling_hz: 128.,
                channels: vec!["F3".into(); 2],
                unit: None,
                file_name: None,
            };
            assert!(registry
                .register_with_format(scope.project, "recording", &sha, Some(invalid_format))
                .is_err());
            let new = registry.register_with_format(
                scope.project,
                "recording",
                &sha,
                Some(format.clone()),
            )?;
            assert_eq!(new.version, 2);
            assert_eq!(new.format, Some(format));
            assert_eq!(registry.get(scope.project, "recording", 2)?, new);
            Ok(vec![new, old])
        })
        .unwrap();
        let list = |scope: &ProjectBlobs<'_>| scope.store.registry().list(scope.project);
        assert_eq!(
            in_project(&native, &BlobState::default(), "study", list).unwrap(),
            editions
        );
        native.store.select_project("other").unwrap();
        assert!(in_project(&native, &state, "other", list)
            .unwrap()
            .is_empty());
        assert_eq!(
            in_project(&native, &state, "study", list).unwrap_err().code,
            "blob_project_changed"
        );
        assert_eq!(
            picked_media_type(Path::new("scan.NII.GZ")),
            "application/x-nifti"
        );
        assert_eq!(
            picked_media_type(Path::new("scan.nii")),
            "application/x-nifti"
        );
        assert_eq!(picked_media_type(Path::new("values.CSV")), "text/csv");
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

    fn nifti_bytes([nx, ny, nz]: [i16; 3], voxels: impl IntoIterator<Item = i16>) -> Vec<u8> {
        let mut bytes = vec![0; 352];
        bytes[..4].copy_from_slice(&348i32.to_le_bytes());
        for (offset, v) in [(40, 3), (42, nx), (44, ny), (46, nz), (70, 4), (72, 16)] {
            bytes[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
        }
        for offset in [80, 84, 88] {
            bytes[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
        }
        bytes[108..112].copy_from_slice(&352f32.to_le_bytes());
        bytes[344..348].copy_from_slice(b"n+1\0");
        bytes.extend(voxels.into_iter().flat_map(i16::to_le_bytes));
        bytes
    }

    fn nifti_fixture(
        dims: [i16; 3],
        voxels: impl IntoIterator<Item = i16>,
    ) -> (tempfile::TempDir, Arc<NativeHost>, BlobState, String) {
        fixture(&nifti_bytes(dims, voxels))
    }

    #[test]
    fn anisotropic_spacing_follows_ras_columns_rows_pooling_and_oblique_steps() {
        let mut bytes = nifti_bytes([6, 7, 5], 0..210);
        bytes[254..256].copy_from_slice(&1i16.to_le_bytes());
        // Storage axes increase toward S, L, A. In RAS order the spacings are 1, 2, 4.
        for (at, value) in [
            (80, 4f32),
            (84, 1.),
            (88, 2.),
            (312, 4.),
            (284, -1.),
            (304, 2.),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let (_dir, native, state, sha) = fixture(&bytes);
        in_project(&native, &state, "study", |scope| {
            for (axis, expected) in [
                ("axial", [1., 2.]),
                ("coronal", [1., 4.]),
                ("sagittal", [2., 4.]),
            ] {
                assert_eq!(nifti_slice(scope, &sha, axis.into(), 0)?.spacing, expected);
                assert_eq!(
                    nifti_mip_for_project(scope, &sha, axis.into(), 0, 2)?.spacing,
                    expected
                );
                assert_eq!(
                    nifti_overview_for_project(scope, &sha, axis.into(), 0)?.spacing,
                    expected.map(|s| 4. * s)
                );
            }
            let plane = ObliquePlane {
                origin: [2.; 3],
                u_axis: [2., 0., 2.],
                v_axis: [0., -3., 0.],
                width: 3,
                height: 3,
                step: 0.5,
            };
            let [col, row] = nifti_mpr_for_project(scope, &sha, plane)?.spacing;
            assert!((col - 0.5 * (17f32 / 2.).sqrt()).abs() < 1e-6);
            assert_eq!(row, 1.);
            Ok(())
        })
        .unwrap();
    }

    fn assert_nifti_project_scope(
        native: &NativeHost,
        state: &BlobState,
        query: impl Fn(&ProjectBlobs<'_>) -> Result<NiftiSlice>,
    ) {
        let switched = in_project(native, state, "study", |scope| {
            let plane = query(scope)?;
            native.store.select_project("other")?;
            Ok(plane)
        });
        assert_eq!(switched.err().unwrap().code, "blob_project_changed");
        assert_eq!(
            in_project(native, state, "study", &query)
                .err()
                .unwrap()
                .code,
            "blob_project_changed"
        );
        assert_eq!(
            in_project(native, state, "other", query)
                .err()
                .unwrap()
                .code,
            "blob_not_found"
        );
    }

    #[test]
    fn nifti_slice_returns_three_exact_planes_and_rejects_foreign_projects() {
        let (_dir, native, state, sha) = nifti_fixture([2, 3, 4], 0..24);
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
            assert_eq!(slice.spacing, [1., 1.]);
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
        assert_nifti_project_scope(&native, &state, |scope| {
            nifti_slice(scope, &sha, "axial".into(), 0)
        });
    }

    #[test]
    fn nifti_mip_returns_only_slab_maxima_and_rejects_invalid_or_foreign_requests() {
        let voxels = [
            100, 101, 102, 103, -9, 7, -4, 12, -3, 2, -8, 11, 104, 105, 106, 107,
        ];
        let (_dir, native, state, sha) = nifti_fixture([2, 2, 4], voxels);
        let query =
            |scope: &ProjectBlobs<'_>| nifti_mip_for_project(scope, &sha, "axial".into(), 1, 2);
        let mip = in_project(&native, &state, "study", query).unwrap();
        let slice = in_project(&native, &state, "study", |scope| {
            nifti_slice(scope, &sha, "axial".into(), 1)
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(mip).unwrap(),
            serde_json::json!({
                "axis": "axial", "start": 1, "thickness": 2, "dims": [2, 2, 4],
                "spacing": [1.0, 1.0],
                "width": 2, "height": 2, "min": -4.0, "max": 12.0, "bricks_read": 1,
                "manifest_sha256": slice.manifest_sha256, "values": [-3.0, 7.0, -4.0, 12.0]
            })
        );
        for (axis, start, thickness) in [
            ("axial", 0, 0),
            ("axial", 0, 65),
            ("axial", 3, 2),
            ("other", 0, 1),
        ] {
            assert!(in_project(&native, &state, "study", |scope| {
                nifti_mip_for_project(scope, &sha, axis.into(), start, thickness)
            })
            .is_err());
        }
        assert_nifti_project_scope(&native, &state, query);
    }

    #[test]
    fn nifti_overview_pools_partial_cells_and_rejects_invalid_or_foreign_requests() {
        let (_dir, native, state, sha) = nifti_fixture([33, 5, 9], 0..1485);
        let query = |scope: &ProjectBlobs<'_>| {
            nifti_overview_for_project(scope, &sha, "sagittal".into(), 8)
        };
        let overview = in_project(&native, &state, "study", query).unwrap();
        let slice = in_project(&native, &state, "study", |scope| {
            nifti_slice(scope, &sha, "sagittal".into(), 32)
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(overview).unwrap(),
            serde_json::json!({
                "axis": "sagittal", "index": 8, "dims": [9, 2, 3], "source_dims": [33, 5, 9],
                "factor": 4, "width": 2, "height": 3, "min": 626.0, "max": 1484.0,
                "spacing": [4.0, 4.0],
                "bricks_read": 2, "manifest_sha256": slice.manifest_sha256,
                "values": [626.0, 659.0, 1286.0, 1319.0, 1451.0, 1484.0]
            })
        );
        for (axis, index) in [("sagittal", 9), ("other", 0)] {
            assert!(in_project(&native, &state, "study", |scope| {
                nifti_overview_for_project(scope, &sha, axis.into(), index)
            })
            .is_err());
        }
        assert_nifti_project_scope(&native, &state, query);
    }

    #[test]
    fn nifti_mpr_reslices_oblique_plane_and_rejects_invalid_or_foreign_requests() {
        // Only the far corner is nonzero, so the trilinear field is 64*x*y*z.
        let (_dir, native, state, sha) = nifti_fixture([2; 3], [0, 0, 0, 0, 0, 0, 0, 64]);
        let plane = ObliquePlane {
            origin: [0.5; 3],
            u_axis: [1., 2., 2.],
            v_axis: [2., 1., -2.],
            width: 2,
            height: 2,
            step: 0.375,
        };
        let query = |scope: &ProjectBlobs<'_>| nifti_mpr_for_project(scope, &sha, plane);
        let mpr = in_project(&native, &state, "study", query).unwrap();
        let slice = in_project(&native, &state, "study", |scope| {
            nifti_slice(scope, &sha, "axial".into(), 0)
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(mpr).unwrap(),
            serde_json::json!({
                "mode": "oblique", "origin": plane.origin, "u_axis": plane.u_axis,
                "v_axis": plane.v_axis, "step": 0.375, "dims": [2, 2, 2],
                "spacing": [0.375, 0.375],
                "width": 2, "height": 2, "min": 3.125, "max": 15.125, "bricks_read": 1,
                "manifest_sha256": slice.manifest_sha256, "values": [3.125, 11.8125, 3.9375, 15.125]
            })
        );
        let invalid_axes = ObliquePlane {
            v_axis: plane.u_axis,
            ..plane
        };
        assert_eq!(
            in_project(&native, &state, "study", |scope| {
                nifti_mpr_for_project(scope, &sha, invalid_axes)
            })
            .err()
            .unwrap()
            .code,
            "invalid_nifti"
        );
        for (width, height) in [(0, 2), (1025, 2), (2, 0), (2, 1025)] {
            assert_eq!(
                in_project(&native, &state, "study", |scope| {
                    nifti_mpr_for_project(
                        scope,
                        &sha,
                        ObliquePlane {
                            width,
                            height,
                            ..plane
                        },
                    )
                })
                .err()
                .unwrap()
                .code,
                "invalid_blob_request"
            );
        }
        assert_nifti_project_scope(&native, &state, query);
    }
}
