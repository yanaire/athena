#![forbid(unsafe_code)]

use anyhow::{Context, Result};
use clap::Parser;
use std::{env, path::PathBuf};
use t3_server::{Options, start};

#[derive(Parser)]
#[command(version, about = "Run the Rust T3 Code host on loopback")]
struct Args {
    /// Service launch suppresses the bootstrap credential and reuses a stable port.
    #[arg(long, hide = true)]
    service: bool,
    /// Project to open at startup.
    #[arg(default_value = ".")]
    project: PathBuf,
    /// Dedicated T3 Code data directory. The T3 installation is never opened for writing.
    #[arg(long)]
    base_dir: Option<PathBuf>,
    /// Import history for the selected project from a standalone T3 v2 SQLite snapshot into an empty profile.
    #[arg(long)]
    import_t3: Option<PathBuf>,
    /// Folder containing index.html from the T3 web build.
    #[arg(long)]
    web_dir: Option<PathBuf>,
    /// Additional folders to offer in the project picker.
    #[arg(long)]
    allow_root: Vec<PathBuf>,
    /// Also listen on private IPv4 interfaces for LAN clients.
    #[arg(long, conflicts_with = "host")]
    lan: bool,
    /// Private IPv4 interface, in addition to loopback.
    #[arg(long)]
    host: Option<std::net::Ipv4Addr>,
    /// Use an ephemeral local port unless specified.
    #[arg(long, default_value_t = 0)]
    port: u16,
}

#[tokio::main]
async fn main() -> Result<std::process::ExitCode> {
    if t3_server::device_command_selected() {
        return t3_server::run_device_command()
            .await
            .map(|()| std::process::ExitCode::SUCCESS);
    }
    if t3_server::bridge::selected() {
        return t3_server::bridge::run()
            .await
            .map(|()| std::process::ExitCode::SUCCESS);
    }
    let args = Args::parse();
    if let Err(code) = t3_server::policy::validate_startup() {
        return Ok(code);
    }
    let state = args
        .base_dir
        .or_else(|| env::home_dir().map(|home| home.join(".t3-rust")))
        .context("Use --base-dir to choose a T3 Code state directory")?;
    t3_server::launch_selected_release(&state)?;
    let mut options = Options::new(args.project, state.clone());
    options.always_on = args.service;
    options.persistent_port = args.service;
    options.port = args.port;
    options.lan = if args.lan {
        Some(std::net::Ipv4Addr::UNSPECIFIED)
    } else {
        args.host
    };
    options.import_t3 = args.import_t3;
    options.roots = args.allow_root;
    options.web = args.web_dir;
    if options.web.is_none() && !t3_server::WEB_BUNDLED {
        eprintln!(
            "API only. Run scripts/build-web before building this binary to include the Rust client."
        );
    }
    let server = start(options).await?;
    if args.service {
        println!("T3 Code service listening at {}", server.address);
    } else {
        println!("pairingUrl: {}", server.pairing_url());
    }
    let restart = server.wait_for_restart().await?;
    server.stop().await?;
    if restart {
        t3_server::launch_selected_release(&state)?;
    }
    Ok(std::process::ExitCode::SUCCESS)
}
