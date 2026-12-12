use super::*;
use std::io::{IsTerminal, Write};
use t3_server::service;

#[derive(clap::Args)]
pub(super) struct Install {
    /// Serve this project at startup. Defaults to a separate empty workspace.
    #[arg(long)]
    project: Option<PathBuf>,
    #[arg(long)]
    port: Option<u16>,
    /// In addition to loopback, listen on private IPv4 interfaces.
    #[arg(long,conflicts_with_all=["no_lan","host"])]
    lan: bool,
    #[arg(long, conflicts_with = "host")]
    no_lan: bool,
    #[arg(long)]
    host: Option<std::net::Ipv4Addr>,
    /// Allow replacing a newer installed service.
    #[arg(long)]
    allow_downgrade: bool,
    /// Allow interruption of active turns and terminals.
    #[arg(long)]
    force: bool,
}
impl Install {
    fn input(&self) -> Result<Value> {
        Ok(
            json!({"lan":(self.lan||self.no_lan).then_some(self.lan),"host":self.host,
            "project":self.project.as_deref().map(folder).transpose()?,"port":self.port,
            "allowDowngrade":self.allow_downgrade,"force":self.force}),
        )
    }
}
#[derive(clap::Args)]
pub(super) struct Up {
    #[command(flatten)]
    install: Install,
    #[arg(long, conflicts_with = "no_connect")]
    connect: bool,
    #[arg(long)]
    no_connect: bool,
    /// Keep current routes without prompting. Authorize T3 Connect on first setup.
    #[arg(long, short = 'y')]
    yes: bool,
    /// Use an OAuth device code instead of the local browser.
    #[arg(long)]
    headless: bool,
    #[arg(long, conflicts_with = "headless")]
    no_open: bool,
}
#[derive(Subcommand)]
pub(super) enum Action {
    /// Register or reconcile the per-user service. Defaults to loopback.
    Install(Install),
    /// Repoint an installed service at the current build.
    Update(Install),
    /// Start a previously stopped service.
    Start,
    /// Restart the service without changing its settings.
    Restart {
        #[arg(long)]
        force: bool,
    },
    /// Stop it and leave the installation in place.
    Stop {
        #[arg(long)]
        force: bool,
    },
    /// Unregister the service. Profiles, projects and logs stay in place.
    Uninstall {
        #[arg(long)]
        force: bool,
    },
    Status,
    #[command(hide = true)]
    Run,
}

fn prompt(label: &str, default: bool) -> Result<bool> {
    eprint!("{label} {} ", if default { "[Y/n]" } else { "[y/N]" });
    std::io::stderr().flush()?;
    let mut answer = String::new();
    ensure!(
        std::io::stdin().read_line(&mut answer)? > 0,
        "Setup cancelled"
    );
    match answer.trim().to_ascii_lowercase().as_str() {
        "" => Ok(default),
        "yes" | "y" => Ok(true),
        "no" | "n" => Ok(false),
        _ => anyhow::bail!("Answer yes or no"),
    }
}

impl Client {
    pub(super) async fn service(&self, action: Action) -> Result<()> {
        let (operation, args) = match action {
            Action::Run => return service::launch(&self.profile),
            Action::Status => ("status", json!({})),
            Action::Start => ("start", json!({})),
            Action::Stop { force } => ("stop", json!({"force":force})),
            Action::Restart { force } => ("restart", json!({"force":force})),
            Action::Install(install) => ("install", install.input()?),
            Action::Update(install) => ("update", install.input()?),
            Action::Uninstall { force } => ("uninstall", json!({"force":force})),
        };
        let result = service::manage(&self.profile, operation, args).await?;
        self.data(&result);
        Ok(())
    }
    pub(super) async fn up(&self, flags: Up) -> Result<()> {
        let mut input = flags.install.input()?;
        let status = service::manage(&self.profile, "status", json!({})).await?;
        ensure!(
            status["otherBaseDir"].is_null(),
            "A different profile owns the service. Check t3 service status."
        );
        ensure!(
            status["owner"].is_null() || status["owner"] == "service",
            "Close this profile's desktop or foreground host before starting a service."
        );
        let mut selected = if flags.connect {
            Some(true)
        } else if flags.no_connect {
            Some(false)
        } else {
            None
        };
        if selected.is_none() && input["lan"].is_null() && input["host"].is_null() {
            if flags.yes {
                if status["installed"] != true {
                    selected = Some(true);
                }
            } else {
                ensure!(
                    std::io::stdin().is_terminal(),
                    "Choose --connect, --no-connect, --lan, --no-lan or --yes"
                );
                let control = t3_server::ConnectControl::open(&self.profile).await?;
                let view = control.call("desktop.connect.overview", json!({})).await?;
                selected = Some(prompt(
                    "Enable remote access via T3 Connect?",
                    view["linked"] == true || status["installed"] != true,
                )?);
                input["lan"] = json!(prompt(
                    "Allow pairing over HTTP on the local network?",
                    status["lan"] == true
                )?);
            }
        }
        if flags.yes {
            input["force"] = json!(true);
        }
        input["connect"] = json!(selected);
        service::check_routes(&self.profile, &input)?;
        let mut remote = Value::Null;
        if let Some(enabled) = selected {
            let control = t3_server::ConnectControl::open(&self.profile).await?;
            let view = control.call("desktop.connect.overview", json!({})).await?;
            if enabled {
                if view["managedTunnelActive"] == true && view["linkRevoked"] != true {
                    remote = view;
                } else {
                    ensure!(
                        view["loginConfigured"] == true,
                        "Configure T3 Connect login first, or choose --no-connect"
                    );
                    super::connect::installer(&control, true).await?;
                    super::connect::login(&control, flags.headless, flags.no_open, false).await?;
                    remote = control.call("desktop.connect.link", json!({})).await?;
                }
            } else if view["linked"] == true || view["desiredLinkMode"].is_string() {
                remote = control
                    .call("desktop.connect.disconnect", json!({}))
                    .await?;
            }
        }
        let mut result = service::manage(&self.profile, "install", input).await?;
        if !remote.is_null() {
            result["connect"] = remote;
        }
        self.data(&result);
        Ok(())
    }

    pub(super) async fn status(&self) -> Result<()> {
        let host = self.call("host.status", json!({})).await;
        let mut data = host.unwrap_or_else(|_| json!({"running":false,"profile":self.profile}));
        if data["pid"].is_number() {
            data["running"] = json!(true);
        }
        match service::manage(&self.profile, "status", json!({})).await {
            Ok(service) => data["service"] = service,
            Err(error) => data["service"] = json!({"error":error.to_string()}),
        }
        if data["running"] == true {
            if let Ok(view) = self.call("desktop.connect.overview", json!({})).await {
                data["connect"] = view;
            }
        } else if self.profile.join("t3-code.sqlite").is_file()
            && let Ok(control) = t3_server::ConnectControl::open(&self.profile).await
            && let Ok(view) = control.call("desktop.connect.overview", json!({})).await
        {
            data["connect"] = view;
        }
        self.data(&data);
        Ok(())
    }
}
