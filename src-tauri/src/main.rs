#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod native;

use anyhow::{ensure, Context, Result};
use std::{
    env,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{
    webview::NewWindowResponse, AppHandle, Manager, RunEvent, State, Url, WebviewUrl,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogKind};

#[derive(Default)]
struct Desktop {
    stopping: AtomicBool,
    stopped: AtomicBool,
    workspace_close: Mutex<Option<String>>,
}

fn is_local_app_asset(url: &Url) -> bool {
    ((url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (cfg!(target_os = "windows")
            && url.scheme() == "http"
            && url.host_str() == Some("tauri.localhost")))
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
}

fn focus(app: &AppHandle) {
    if let Some(window) = workspace_window(app) {
        if let Err(error) = window.unminimize().and_then(|()| window.set_focus()) {
            eprintln!("Could not focus Athena: {error}");
        }
    }
}

fn workspace_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.get_webview_window(native::WINDOW)
}

fn show_failure(app: &AppHandle, headline: &str, detail: &str) {
    let exit = app.clone();
    let mut dialog = app
        .dialog()
        .message(detail)
        .title(headline)
        .kind(MessageDialogKind::Error);
    if let Some(window) = workspace_window(app) {
        dialog = dialog.parent(&window);
    }
    dialog.show(move |_| exit.exit(1));
}

fn startup_native(app: &tauri::App) -> Result<()> {
    let data = match env::var_os("ATHENA_NATIVE_DATA_DIR") {
        Some(path) => PathBuf::from(path),
        None => app
            .path()
            .local_data_dir()?
            .join(format!("{}-native", app.config().identifier)),
    };
    ensure!(
        data.is_absolute(),
        "ATHENA_NATIVE_DATA_DIR must be absolute"
    );
    #[cfg(target_os = "windows")]
    let helper = Some(
        app.path()
            .resource_dir()?
            .join("host/runtime/windows-private-storage.exe"),
    );
    #[cfg(not(target_os = "windows"))]
    let helper = None;
    let host = native::NativeHost::with_launcher(
        &data.join("athena-core.sqlite"),
        helper,
        athena_providers::desktop_provider(),
    )?;
    app.manage(native::compute::ComputeService::new(
        Arc::clone(&host),
        &data.join("athena-core.sqlite"),
    ));
    app.manage(Arc::clone(&host));
    let viewport = qa_viewport().unwrap_or((1340, 900));
    let window =
        WebviewWindowBuilder::new(app, native::WINDOW, WebviewUrl::App("native.html".into()))
            .title("Athena")
            .inner_size(f64::from(viewport.0), f64::from(viewport.1))
            .min_inner_size(680.0, 480.0)
            .incognito(true)
            .disable_drag_drop_handler()
            .devtools(false)
            .center()
            .on_navigation(|url| is_local_app_asset(url) && url.path() == "/native.html")
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .build()?;
    if qa_viewport().is_some() {
        // AppKit constrains the initial frame to the display, even for an isolated QA window.
        window.set_size(tauri::LogicalSize::new(viewport.0, viewport.1))?;
    }
    host.start_scheduler(app.handle().clone());
    Ok(())
}

fn startup(app: &tauri::App) -> Result<()> {
    startup_native(app)
}

fn request_shutdown(app: &AppHandle, state: &State<'_, Desktop>) {
    if state.stopping.load(Ordering::Acquire) {
        return;
    }
    let Some(window) = workspace_window(app) else {
        wait_for_shutdown(app, state);
        return;
    };
    let request_id = uuid::Uuid::new_v4().to_string();
    {
        let mut pending = state.workspace_close.lock().expect("workspace close lock");
        if pending.is_some() {
            return;
        }
        *pending = Some(request_id.clone());
    }

    let flush_event = format!(
        "window.dispatchEvent(new CustomEvent('athena-workspace-flush', {{detail:'{request_id}'}}))"
    );
    if window.eval(flush_event).is_err() {
        complete_workspace_close(app, &request_id, false);
        app.dialog()
            .message("Athena could not check Workspace recovery. Try closing it again.")
            .title("Athena is still open")
            .kind(MessageDialogKind::Error)
            .show(|_| {});
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        if complete_workspace_close(&app, &request_id, false) {
            let _ = window.eval(format!(
                "window.dispatchEvent(new CustomEvent('athena-workspace-flush-cancelled', {{detail:'{request_id}'}}))"
            ));
        }
    });
}

fn complete_workspace_close(app: &AppHandle, request_id: &str, saved: bool) -> bool {
    let state = app.state::<Desktop>();
    {
        let mut pending = state.workspace_close.lock().expect("workspace close lock");
        if pending.as_deref() != Some(request_id) {
            return false;
        }
        *pending = None;
    }
    if saved {
        wait_for_shutdown(app, &state);
    }
    true
}

fn wait_for_shutdown(app: &AppHandle, state: &State<'_, Desktop>) {
    if !state.stopping.swap(true, Ordering::AcqRel) {
        let exit = app.clone();
        if let Some(host) = app.try_state::<Arc<native::NativeHost>>() {
            let host = Arc::clone(host.inner());
            host.stop();
            tauri::async_runtime::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(12), host.drain()).await;
                finish_shutdown(&exit);
            });
            return;
        }
        finish_shutdown(&exit);
    }
}

fn finish_shutdown(app: &AppHandle) {
    app.state::<Desktop>()
        .stopped
        .store(true, Ordering::Release);
    app.exit(0);
}

fn qa_viewport() -> Option<(u16, u16)> {
    let size = env::var("ATHENA_QA_VIEWPORT").ok()?;
    let (w, h) = size.split_once('x')?;
    let (w, h) = (w.parse::<u16>().ok()?, h.parse::<u16>().ok()?);
    ((680..=3840).contains(&w) && (480..=2160).contains(&h)).then_some((w, h))
}

fn main() -> Result<()> {
    let mut context = tauri::generate_context!();
    if qa_viewport().is_some() {
        use sha2::{Digest, Sha256};
        // A temporary QA library must never activate the user's running app.
        let path = PathBuf::from(
            env::var_os("ATHENA_NATIVE_DATA_DIR").context("Missing temporary QA library")?,
        )
        .canonicalize()?;
        ensure!(
            path.starts_with(env::temp_dir().canonicalize()?) && path.is_dir(),
            "QA window requires an isolated temporary library"
        );
        let suffix = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
        context
            .config_mut()
            .identifier
            .push_str(&format!(".qa{}", &suffix[..16]));
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| focus(app)))
        .plugin(tauri_plugin_dialog::init())
        .manage(Desktop::default())
        .manage(native::browser::tabs::Browser::default())
        .invoke_handler(tauri::generate_handler![
            native::native_bootstrap,
            native::native_create_project,
            native::native_select_project,
            native::native_create_session,
            native::native_select_session,
            native::native_rename_session,
            native::native_load_appearance_preferences,
            native::native_save_appearance_preferences,
            native::workspace_state::native_workspace_state_load,
            native::workspace_state::native_workspace_state_save,
            native::workspace_state::native_workspace_state_flushed,
            native::native_list_models,
            native::native_select_model,
            native::provider_settings::native_provider_catalog,
            native::provider_settings::native_list_provider_profiles,
            native::provider_settings::native_save_provider_profile,
            native::provider_settings::native_remove_provider_profile,
            native::provider_settings::native_activate_provider_profile,
            native::provider_settings::native_set_provider_key,
            native::provider_settings::native_revoke_provider_key,
            native::provider_settings::native_test_provider_connection,
            native::provider_settings::native_discover_provider_models,
            native::provider_settings::native_select_provider_model,
            native::chatgpt_oauth::chatgpt_oauth_status,
            native::chatgpt_oauth::chatgpt_oauth_login,
            native::chatgpt_oauth::chatgpt_oauth_logout,
            native::chatgpt_oauth::chatgpt_oauth_chat_turn,
            native::chatgpt_oauth::antigravity_environment_status,
            native::local_workspace::native_pick_project_folder,
            native::local_workspace::native_get_project_folders,
            native::local_workspace::native_open_project_folder,
            native::local_workspace::native_sync_chat_history,
            native::local_workspace::native_list_all_project_sessions,
            native::local_workspace::native_delete_session,
            native::local_workspace::native_delete_project,
            native::migration::native_migration_detect,
            native::migration::native_migration_plan,
            native::migration::native_migration_execute,
            native::migration::native_migration_status,
            native::migration::native_migration_rollback,
            native::study::native_study_start,
            native::study::native_study_status,
            native::study::native_study_events,
            native::study::native_study_discover_tools,
            native::study::native_study_inspect_tool,
            native::study::native_study_resume,
            native::study::native_study_pause,
            native::study::native_study_cancel,
            native::autonomous::native_mission_create,
            native::autonomous::native_mission_start,
            native::autonomous::native_mission_status,
            native::autonomous::native_mission_iterations,
            native::autonomous::native_mission_artifacts,
            native::autonomous::native_mission_pause,
            native::autonomous::native_mission_steer,
            native::autonomous::native_mission_resume,
            native::autonomous::native_mission_cancel,
            native::notebook::native_notebook_create,
            native::notebook::native_notebook_open,
            native::notebook::native_notebook_list,
            native::notebook::native_notebook_import_ipynb,
            native::notebook::native_notebook_export_ipynb,
            native::notebook::native_notebook_attach_dataset,
            native::notebook::native_notebook_kernels,
            native::notebook::native_notebook_kernel_start,
            native::notebook::native_notebook_execute_cell,
            native::notebook::native_notebook_save_cell,
            native::notebook::native_notebook_add_cell,
            native::notebook::native_notebook_interrupt,
            native::notebook::native_notebook_restart,
            native::notebook::native_notebook_shutdown,
            native::notebook::native_notebook_variables,
            native::notebook::native_notebook_history,
            native::notebook::native_notebook_publish_artifact,
            native::local_ai::native_local_ai_discover,
            native::local_ai::native_local_ai_test_connection,
            native::local_ai::native_local_ai_probe_capabilities,
            native::local_ai::native_local_ai_select_model,
            native::local_ai::native_local_ai_benchmark,
            native::local_ai::native_local_ai_cancel,
            native::local_ai::native_local_ai_hardware_status,
            native::compute::native_compute_register_target,
            native::compute::native_compute_list_targets,
            native::compute::native_compute_approve_host_key,
            native::compute::native_compute_discover_environment,
            native::compute::native_compute_submit_job,
            native::compute::native_compute_job_status,
            native::compute::native_compute_job_logs,
            native::compute::native_compute_cancel_job,
            native::compute::native_compute_reconnect,
            native::compute::native_compute_download_result,
            native::plugin_sdk::native_plugin_sdk_discover,
            native::plugin_sdk::native_plugin_sdk_request_permission,
            native::plugin_sdk::native_plugin_sdk_validate,
            native::plugin_sdk::native_plugin_sdk_install,
            native::plugin_sdk::native_plugin_sdk_set_enabled,
            native::plugin_sdk::native_plugin_sdk_invoke,
            native::plugin_sdk::native_plugin_sdk_surface_html,
            native::plugin_sdk::native_plugin_sdk_read_artifact,
            native::plugin_sdk::native_plugin_sdk_uninstall,
            native::native_send,
            native::research_bundle::native_bundle_export_preview,
            native::research_bundle::native_bundle_export,
            native::research_bundle::native_bundle_import_preview,
            native::research_bundle::native_bundle_import_atomic,
            native::research_bundle::native_bundle_restore_dataset,
            native::research_bundle::native_bundle_verify_reproduction,
            native::native_cancel,
            native::native_replay,
            native::scheduler::native_list_reminders,
            native::scheduler::native_reminder_schedules,
            native::scheduler::native_reminder_create,
            native::scheduler::native_reminder_stop,
            native::scheduler::native_measurement_snapshot,
            native::scheduler::native_measurement_create,
            native::scheduler::native_measurement_stop,
            native::bots::native_bot_list,
            native::bots::native_bot_create,
            native::bots::native_bot_configure,
            native::bots::native_bot_delete,
            native::bots::native_bot_open_session,
            native::bots::native_bot_send,
            native::team::native_team_send,
            native::team::native_conversation_send,
            native::chat_mcp::native_chat_mcp_tools,
            native::chat_mcp::native_chat_mcp_call,
            native::signal_rms::native_signal_rms_send,
            native::extensions::native_extension_snapshot,
            native::extensions::native_extension_change,
            native::engineering::native_engineering_run,
            native::engineering::native_engineering_catalog,
            native::engineering::native_engineering_configure,
            native::engineering_v2::native_engineering_v2_capabilities,
            native::engineering_v2::native_engineering_v2_plan,
            native::engineering_v2::native_engineering_v2_execute,
            native::engineering_v2::native_engineering_v2_receipts,
            native::engineering::native_engineering_status,
            native::engineering::native_engineering_submit,
            native::engineering::native_engineering_chat,
            native::analysis::native_analysis_run,
            native::knowledge::native_knowledge_read,
            native::knowledge::native_knowledge_write,
            native::research_api::native_paper_search,
            native::research_api::native_research_board,
            native::research_api::workflow::native_emg_analyze,
            native::research_api::workflow::native_numeric_mission,
            native::research_api::workflow::native_paper_write,
            native::research_api::workflow::native_paper_export,
            native::research_api::native_verify_citation,
            native::browser::native_browser_references,
            native::browser::native_browser_open,
            native::browser::tabs::native_browser_control,
            native::browser::native_browser_acquire_pdf,
            native::browser_use::browser_use_status,
            native::browser_use::browser_use_execute_action,
            native::computer_use::computer_use_status,
            native::computer_use::computer_use_resolve_route,
            native::computer_use::computer_use_execute_step,
            native::embedded_browser::embedded_browser_open,
            native::embedded_browser::embedded_browser_navigate,
            native::embedded_browser::embedded_browser_resize,
            native::embedded_browser::embedded_browser_hide,
            native::pty_terminal::pty_spawn,
            native::pty_terminal::pty_write,
            native::pty_terminal::pty_resize,
            native::pty_terminal::pty_kill,
            native::blobs::native_blob_import_stream,
            native::blobs::native_blob_register_dataset,
            native::blobs::native_blob_list,
            native::blobs::native_blob_metadata,
            native::blobs::native_blob_read_range,
            native::blobs::native_blob_signal_viewport,
            native::blobs::native_blob_nifti_slice,
            native::blobs::native_blob_nifti_mip,
            native::blobs::native_blob_nifti_overview,
            native::blobs::native_blob_nifti_mpr,
            native::blobs::native_blob_cancel,
            native::blobs::native_blob_quota_status,
            native::blobs::native_blob_verify_integrity,
            native::blobs::native_blob_resolve_version,
            native::publications::native_publication_list,
            native::publications::native_publication_read,
            native::publications::native_publication_pdf,
            native::publications::native_publication_figure,
            native::publications::native_attachment_import,
            native::publications::native_publication_save
        ])
        .setup(|app| {
            if let Err(error) = startup(app) {
                app.state::<Desktop>()
                    .stopped
                    .store(true, Ordering::Release);
                show_failure(app.handle(), "Athena could not start", &error.to_string());
            }
            Ok(())
        })
        .build(context)?;

    app.run(|app, event| match event {
        RunEvent::WindowEvent {
            event: WindowEvent::CloseRequested { api, .. },
            label,
            ..
        } if label == native::WINDOW => {
            api.prevent_close();
            app.exit(0);
        }
        RunEvent::ExitRequested { api, .. } => {
            let state = app.state::<Desktop>();
            if !state.stopped.load(Ordering::Acquire) {
                api.prevent_exit();
                request_shutdown(app, &state);
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => focus(app),
        _ => {}
    });
    Ok(())
}
