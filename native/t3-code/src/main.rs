//! The native client uses the workspace library directly. No browser, IPC
//! bridge, localhost server, Node package or compiled web asset is needed.
#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod chat;
mod commands;
mod forge;
mod inbox;
mod jobs;
mod locale;
mod mark;
mod markdown;
mod panels;
#[path = "../common/prompt_history.rs"]
mod prompt_history;
#[path = "../common/prompt_stash.rs"]
mod prompt_stash;
mod settings;
#[cfg(any(target_os = "macos", test))]
mod shutdown;
#[cfg(feature = "smoke")]
mod smoke;
#[path = "../common/prompt_suggestion.rs"]
mod suggestion;
mod theme;
mod voice;

use anyhow::{Context, Result};
use clap::Parser;
use std::{env, path::PathBuf, sync::Arc};
use t3_server::{NativeHost, Options};

#[derive(Parser)]
#[command(version, about = "Unofficial Rust client based on T3 Code")]
struct Args {
    project: Option<PathBuf>,
    #[arg(long)]
    base_dir: Option<PathBuf>,
    #[arg(long)]
    allow_root: Vec<PathBuf>,
    #[arg(long)]
    import_t3: Option<PathBuf>,
    #[cfg(feature = "smoke")]
    #[arg(long)]
    smoke: Option<PathBuf>,
}

impl Args {
    fn restoring_window(&self) -> bool {
        self.project.is_none() && self.import_t3.is_none()
    }
}

fn main() -> Result<std::process::ExitCode> {
    if t3_server::device_command_selected() {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(t3_server::run_device_command())
            .map(|()| std::process::ExitCode::SUCCESS);
    }
    if t3_server::bridge::selected() {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(t3_server::bridge::run())
            .map(|()| std::process::ExitCode::SUCCESS);
    }
    let args = Args::parse();
    if let Err(code) = t3_server::policy::validate_startup() {
        return Ok(code);
    }
    #[cfg(feature = "smoke")]
    if args.smoke.is_some() && (args.project.is_none() || args.base_dir.is_none()) {
        anyhow::bail!("Select an isolated test folder and profile");
    }
    let restoring = args.restoring_window();
    let state = args
        .base_dir
        .or_else(|| env::home_dir().map(|p| p.join(".t3-rust")))
        .context("Use --base-dir to select a profile")?;
    t3_server::launch_selected_release(&state)?;
    let update_profile = state.clone();
    let runtime = tokio::runtime::Runtime::new()?;
    let service = if restoring {
        runtime.block_on(NativeHost::restore_window(state, args.allow_root))?
    } else {
        let project = match args.project {
            Some(p) => p,
            None => NativeHost::default_project(&state)?,
        };
        let mut opts = Options::new(project, state);
        opts.roots = args.allow_root;
        opts.import_t3 = args.import_t3;
        runtime.block_on(NativeHost::start(opts))?
    };
    let workspace = service.workspace();
    let handle = runtime.handle().clone();
    let icon = mark::icon();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360., 880.])
            // Use a distinct caption, keeping the existing eframe application ID.
            .with_title(locale::Language::default().window_title(false))
            .with_min_inner_size([840., 560.])
            .with_icon(Arc::new(icon))
            .with_app_id("local.t3code.rust"),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let shutdown = std::rc::Rc::new(shutdown::Shutdown::new(async move {
        let restart = service.workspace().restart_ready();
        service.stop().await?;
        Ok(restart)
    }));
    #[cfg(target_os = "macos")]
    let on_exit = std::rc::Rc::clone(&shutdown);
    let result = eframe::run_native(
        "Code · Rust  |  비공식 T3 Code 포크",
        options,
        Box::new(move |cc| {
            let app = app::App::new(
                &cc.egui_ctx,
                workspace,
                handle,
                #[cfg(target_os = "macos")]
                on_exit,
            );
            #[cfg(feature = "smoke")]
            let app = app.with_smoke(args.smoke);
            Ok(Box::new(app))
        }),
    );
    #[cfg(target_os = "macos")]
    let restart = runtime.block_on(shutdown.finish())?;
    #[cfg(not(target_os = "macos"))]
    let restart = {
        let restart = service.workspace().restart_ready();
        runtime.block_on(service.stop())?;
        restart
    };
    drop(runtime);
    if restart {
        t3_server::launch_selected_release(&update_profile)?;
    }
    result.map_err(|e| anyhow::anyhow!("Native window failed: {e}"))?;
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn neither_explicit_folder_nor_import_is_a_window_restore() {
        for (args, expected) in [
            (vec!["t3"], true),
            (vec!["t3", "--base-dir", "fixture"], true),
            (vec!["t3", "folder"], false),
            (vec!["t3", "--import-t3", "snapshot"], false),
            (vec!["t3", "folder", "--import-t3", "snapshot"], false),
        ] {
            assert_eq!(
                Args::try_parse_from(args).unwrap().restoring_window(),
                expected
            );
        }
    }
}
