#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(feature = "native-only"))]
mod legacy_keychain;
mod native;
#[cfg(not(feature = "native-only"))]
mod sidecar;

#[cfg(not(feature = "native-only"))]
use anyhow::Context as _;
use anyhow::{ensure, Result};
#[cfg(not(feature = "native-only"))]
use sidecar::{Notice, Sidecar};
use std::{
    env,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
#[cfg(not(feature = "native-only"))]
use std::{path::Path, sync::Mutex, thread, time::Instant};
#[cfg(not(feature = "native-only"))]
use tauri::webview::{cookie::SameSite, Cookie, DownloadEvent};
use tauri::{
    webview::NewWindowResponse, AppHandle, Manager, RunEvent, State, Url, WebviewUrl,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogKind};

#[derive(Default)]
struct Desktop {
    #[cfg(not(feature = "native-only"))]
    origin: Mutex<Option<Url>>,
    stopping: AtomicBool,
    stopped: AtomicBool,
}

#[cfg(not(feature = "native-only"))]
fn show_workspace(app: &AppHandle, ready: sidecar::Ready) -> Result<()> {
    let url = Url::parse(&format!("http://127.0.0.1:{}/", ready.port))?;
    let window = app
        .get_webview_window("main")
        .context("Window was closed")?;
    // WebKitGTK withholds Secure cookies from this numeric loopback HTTP
    // origin. Keep the nonpersistent session and navigation scoped to the
    // sidecar. See the transport check in docs/integration/acceptance-report.md.
    window.set_cookie(
        Cookie::build(("athena_desktop", ready.token.clone()))
            .domain("127.0.0.1")
            .path("/")
            .http_only(true)
            .same_site(SameSite::Strict)
            .build(),
    )?;
    // The dispatched setter does not report WebKit errors. Wait for WebKit's
    // cookie store on this worker, never block the GUI thread waiting for it.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        // Wry's WKWebView cookies_for_url compares URL::domain(), which is
        // absent for our IPv4 literal. Compare the native cookie host instead.
        if window.cookies()?.iter().any(|cookie| {
            cookie.name() == "athena_desktop"
                && cookie.value() == ready.token
                && cookie.domain() == url.host_str()
                && cookie.path() == Some("/")
                && cookie.http_only() == Some(true)
        }) {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "The system webview did not accept the private session"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let desktop = app.state::<Desktop>();
    ensure!(
        !desktop.stopping.load(Ordering::Acquire),
        "Athena is quitting"
    );
    *desktop
        .origin
        .lock()
        .map_err(|_| anyhow::anyhow!("Window session unavailable"))? = Some(url.clone());
    window.navigate(url)?;
    Ok(())
}

#[cfg(not(feature = "native-only"))]
fn is_workspace(app: &AppHandle, url: &Url) -> bool {
    app.state::<Desktop>().origin.lock().is_ok_and(|allowed| {
        allowed.as_ref().is_some_and(|base| {
            url.origin() == base.origin() && url.username().is_empty() && url.password().is_none()
        })
    })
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

#[cfg(not(feature = "native-only"))]
fn is_artifact(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/artifacts/") else {
        return false;
    };
    let Some((conversation, artifact)) = rest.split_once('/') else {
        return false;
    };
    [conversation, artifact].iter().all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    })
}

#[cfg(all(target_os = "windows", not(feature = "native-only")))]
fn windows_download_path(download: &Path, proposed: &Path) -> Option<std::path::PathBuf> {
    // WebView2 does not supply WebKit's Downloads collision policy. Keep each
    // scoped response under Downloads and choose a fresh name before accepting.
    let name = proposed.file_name()?.to_str()?;
    if name.is_empty() || name.contains(['/', '\\', ':', '\0']) {
        return None;
    }
    let file = Path::new(name);
    let stem = file.file_stem()?.to_str()?;
    let mut random = [0_u8; 8];
    getrandom::fill(&mut random).ok()?;
    let suffix = hex::encode(random);
    let candidate = match file.extension().and_then(|value| value.to_str()) {
        Some(ext) => download.join(format!("{stem}-{suffix}.{ext}")),
        None => download.join(format!("{stem}-{suffix}")),
    };
    (!candidate.exists()).then_some(candidate)
}

fn focus(app: &AppHandle) {
    if let Some(window) = workspace_window(app) {
        if let Err(error) = window.unminimize().and_then(|()| window.set_focus()) {
            eprintln!("Could not focus Athena: {error}");
        }
    }
}

fn workspace_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    #[cfg(not(feature = "native-only"))]
    if let Some(window) = app.get_webview_window("main") {
        return Some(window);
    }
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

#[cfg(not(feature = "native-only"))]
fn supervise(app: AppHandle, sidecar: Sidecar) {
    let desktop = app.state::<Desktop>();
    let result = sidecar.run(&desktop.stopping, |notice| match notice {
        Notice::Ready(ready) => show_workspace(&app, ready),
    });
    desktop.stopped.store(true, Ordering::Release);
    if desktop.stopping.load(Ordering::Acquire) {
        app.exit(0);
    } else if let Err(error) = result {
        let stranded = app.clone();
        if let Err(error) = app.run_on_main_thread(move || {
            show_failure(&stranded, "Athena could not continue", &error.to_string());
        }) {
            eprintln!("Could not display the Athena startup error: {error}");
            app.exit(1);
        }
    }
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
    app.manage(Arc::clone(&host));
    WebviewWindowBuilder::new(app, native::WINDOW, WebviewUrl::App("native.html".into()))
        .title("Athena")
        .inner_size(1340.0, 900.0)
        .min_inner_size(680.0, 480.0)
        .incognito(true)
        .disable_drag_drop_handler()
        .devtools(false)
        .center()
        .on_navigation(|url| is_local_app_asset(url) && url.path() == "/native.html")
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    host.start_scheduler(app.handle().clone());
    Ok(())
}

#[cfg(not(feature = "native-only"))]
fn startup_legacy(app: &tauri::App) -> Result<()> {
    let main = app.handle().clone();
    let download = app
        .path()
        .download_dir()
        .context("The Downloads folder is unavailable")?;
    WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Athena")
        .inner_size(1340.0, 900.0)
        .min_inner_size(680.0, 480.0)
        .incognito(true)
        .disable_drag_drop_handler()
        .devtools(false)
        .center()
        .on_navigation(move |url| {
            (is_local_app_asset(url) && matches!(url.path(), "/" | "/index.html"))
                || (is_workspace(&main, url) && (url.path() == "/" || is_artifact(url.path())))
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_download(move |view, event| match event {
            DownloadEvent::Requested { url, destination } => {
                if !is_workspace(view.app_handle(), &url) || !is_artifact(url.path()) {
                    return false;
                }
                #[cfg(target_os = "windows")]
                {
                    let Some(path) = windows_download_path(&download, destination) else {
                        return false;
                    };
                    *destination = path;
                }
                // Wry's macOS delegate already supplies a collision-free name.
                destination.parent() == Some(Path::new(&download))
            }
            DownloadEvent::Finished { success, .. } => {
                if !success {
                    view.app_handle()
                        .dialog()
                        .message("Athena could not save the result file to Downloads.")
                        .title("Download failed")
                        .kind(MessageDialogKind::Error)
                        .show(|_| {});
                }
                true
            }
            _ => false,
        })
        .build()?;

    let sidecar = Sidecar::from_app(app)?;
    let app = app.handle().clone();
    thread::Builder::new()
        .name("athena-sidecar".into())
        .spawn(move || supervise(app, sidecar))?;
    Ok(())
}

#[cfg(not(feature = "native-only"))]
fn startup(app: &tauri::App) -> Result<()> {
    match env::var("ATHENA_DESKTOP_ENGINE").as_deref() {
        Ok("native") => startup_native(app),
        Ok("legacy") | Err(env::VarError::NotPresent) => startup_legacy(app),
        _ => anyhow::bail!("ATHENA_DESKTOP_ENGINE must be native or legacy"),
    }
}

#[cfg(feature = "native-only")]
fn startup(app: &tauri::App) -> Result<()> {
    startup_native(app)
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
        #[cfg(feature = "native-only")]
        finish_shutdown(&exit);
        #[cfg(not(feature = "native-only"))]
        thread::spawn(move || {
            // Closing stdin is the clean shutdown signal for the legacy host.
            thread::sleep(Duration::from_secs(12));
            finish_shutdown(&exit);
        });
    }
}

fn finish_shutdown(app: &AppHandle) {
    app.state::<Desktop>()
        .stopped
        .store(true, Ordering::Release);
    app.exit(0);
}

fn main() -> Result<()> {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| focus(app)))
        .plugin(tauri_plugin_dialog::init())
        .manage(Desktop::default())
        .invoke_handler(tauri::generate_handler![
            native::native_bootstrap,
            native::native_create_project,
            native::native_select_project,
            native::native_create_session,
            native::native_select_session,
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
            native::migration::native_migration_detect,
            native::migration::native_migration_plan,
            native::migration::native_migration_execute,
            native::migration::native_migration_status,
            native::migration::native_migration_rollback,
            native::native_send,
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
            native::extensions::native_extension_snapshot,
            native::extensions::native_extension_change,
            native::engineering::native_engineering_run,
            native::engineering::native_engineering_catalog,
            native::engineering::native_engineering_configure,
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
            native::browser::native_browser_acquire_pdf,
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
        .build(tauri::generate_context!())?;

    app.run(|app, event| match event {
        RunEvent::WindowEvent {
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } => {
            api.prevent_close();
            app.exit(0);
        }
        RunEvent::ExitRequested { api, .. } => {
            let state = app.state::<Desktop>();
            if !state.stopped.load(Ordering::Acquire) {
                api.prevent_exit();
                wait_for_shutdown(app, &state);
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => focus(app),
        _ => {}
    });
    Ok(())
}
