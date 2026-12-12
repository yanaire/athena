//! Native host CLI. All management requests use the profile owner's local
//! socket, so a second process never modifies a live SQLite file directly.
#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::ExitCode,
};
use t3_server::{Options, local_request};
use uuid::Uuid;
#[path = "t3/flows.rs"]
mod flows;
#[path = "t3/pair.rs"]
mod pair;
#[path = "t3/policy.rs"]
mod policy;
#[path = "t3/service.rs"]
mod service;
#[path = "t3/threads.rs"]
mod threads;

#[derive(Parser)]
#[command(
    version,
    about = "T3 Code native host tools",
    subcommand_precedence_over_arg = true
)]
struct Args {
    /// Directory to open in the desktop app.
    path: Option<PathBuf>,
    #[arg(long, global = true)]
    base_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    /// Start or focus a desktop workspace.
    #[command(alias = "start")]
    App {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Run a local API host in the foreground.
    Serve {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Also listen on this machine's private IPv4 interfaces.
        #[arg(long, conflicts_with = "host")]
        lan: bool,
        #[arg(long)]
        host: Option<std::net::Ipv4Addr>,
        #[arg(long)]
        allow_root: Vec<PathBuf>,
        #[arg(long)]
        web_dir: Option<PathBuf>,
        #[arg(long)]
        import_t3: Option<PathBuf>,
    },
    /// Request a T3 Connect link for an account, or manage an existing link.
    #[command(args_conflicts_with_subcommands = true)]
    Connect {
        #[arg(long = "for")]
        address: Option<String>,
        #[arg(long, requires = "address")]
        relay_url: Option<String>,
        #[command(subcommand)]
        action: Option<Connect>,
    },
    /// Issue a single-use pairing code and QR for the running host.
    Pair(pair::Args),
    /// Manage the per-user background service.
    #[command(subcommand)]
    Service(service::Action),
    /// Set up the background host and remote access.
    Up(service::Up),
    /// Inspect the administrator's managed policy.
    #[command(subcommand)]
    Policy(policy::Action),
    /// Show host environment and address.
    Status,
    /// Report host resources, provider availability and version control status.
    Doctor,
    /// Write a local diagnostic session and print a draft prompt.
    Triage,
    /// Stage a signed native build or activate a prepared update.
    Update {
        #[arg(required_unless_present = "commit", conflicts_with = "commit")]
        version: Option<String>,
        #[arg(long)]
        nightly: bool,
        /// Restart after installation when the host is idle.
        #[arg(long, conflicts_with = "commit")]
        apply: bool,
        #[arg(long)]
        commit: Option<String>,
    },
    /// Record a report, or list previously saved feedback.
    Feedback {
        #[command(subcommand)]
        command: Option<Feedback>,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        expected: Option<String>,
        #[arg(long)]
        actual: Option<String>,
        #[arg(long, default_value = "")]
        workaround: String,
    },
    #[command(subcommand)]
    Project(threads::Project),
    #[command(subcommand)]
    Thread(threads::Thread),
    #[command(subcommand)]
    Workflow(flows::Workflow),
    #[command(subcommand)]
    Trace(Trace),
}
#[path = "t3/connect.rs"]
mod connect;
use connect::Connect;
#[derive(Subcommand)]
enum Feedback {
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}
#[derive(Subcommand)]
enum Trace {
    Summary {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        since: Option<String>,
    },
}
struct Client {
    profile: PathBuf,
    json: bool,
}

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn rows<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn read_text(value: &str) -> Result<String> {
    if value == "-" {
        use std::io::Read;
        let mut data = String::new();
        std::io::stdin()
            .take(2 * 1024 * 1024 + 1)
            .read_to_string(&mut data)?;
        ensure!(data.len() <= 2 * 1024 * 1024, "Input exceeds 2 MiB");
        Ok(data)
    } else {
        Ok(value.to_owned())
    }
}
fn parse_value(value: &str) -> Result<Value> {
    serde_json::from_str(&read_text(value)?).context("Expected JSON input")
}
fn folder(path: &Path) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "Choose a folder");
    let path = path.canonicalize().context("Folder not found")?;
    ensure!(path.is_dir(), "Expected a directory");
    Ok(path)
}
impl Client {
    async fn call(&self, method: &str, data: Value) -> Result<Value> {
        local_request(&self.profile, method, data).await
    }
    fn print(&self, value: &Value, plain: impl FnOnce() -> String) {
        if self.json {
            println!("{value}");
        } else {
            println!("{}", plain());
        }
    }
    fn data(&self, value: &Value) {
        self.print(value, || {
            serde_json::to_string_pretty(value).unwrap_or_default()
        });
    }
    async fn desktop(&self, path: &Path) -> Result<()> {
        // Focusing a running desktop can skip NativeHost::start entirely.
        t3_server::policy::check_client("desktop")?;
        let path = folder(path)?;
        if let Ok(status) = self.call("host.status", json!({})).await {
            ensure!(
                status["native"] == true,
                "A headless host already owns this profile"
            );
            let project = self.call("host.openFolder", json!({"path":path})).await?;
            let shell = self.shell().await?;
            let key = if let Some(thread) = rows(&shell, "threads").iter().find(|v| {
                v["projectId"] == project["projectId"]
                    && v["lineage"]["sideChat"] != true
                    && v["lineage"]["workflowStep"] != true
            }) {
                s(thread, "id").to_owned()
            } else {
                let project = rows(&shell, "projects")
                    .iter()
                    .find(|p| p["id"] == project["projectId"])
                    .context("Project not found")?;
                let (model, runtime) = self.defaults(project).await?;
                let thread = id();
                self.call("orchestration.launchThread",json!({"commandId":id(),"threadId":thread,
                    "projectId":project["id"],"title":"New thread","modelSelection":model,"runtimeMode":runtime,
                    "interactionMode":"default","workspaceStrategy":{"type":"root"}})).await?;
                thread
            };
            self.call("host.focus", json!({"threadId":key})).await?;
            self.print(&json!({"threadId":key,"path":path}), || key);
            return Ok(());
        }
        let exe = env::current_exe()?.with_file_name(format!("t3-code{}", env::consts::EXE_SUFFIX));
        ensure!(
            exe.is_file(),
            "Build or install the t3-code desktop executable alongside t3"
        );
        let child = std::process::Command::new(exe)
            .arg(&path)
            .arg("--base-dir")
            .arg(&self.profile)
            .spawn()?;
        self.print(&json!({"pid":child.id(),"path":path}), || {
            format!("Opening {}", path.display())
        });
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<ExitCode> {
    if t3_server::device_command_selected() {
        t3_server::run_device_command().await?;
        return Ok(ExitCode::SUCCESS);
    }
    if t3_server::bridge::selected() {
        t3_server::bridge::run().await?;
        return Ok(ExitCode::SUCCESS);
    }
    let args = Args::parse();
    // Draft checks and template export must work even when the machine policy is broken.
    if matches!(
        &args.action,
        None | Some(
            Command::App { .. } | Command::Serve { .. } | Command::Policy(policy::Action::Show)
        )
    ) && let Err(code) = t3_server::policy::validate_startup()
    {
        return Ok(code);
    }
    let profile = args
        .base_dir
        .or_else(|| env::var_os("T3CODE_BASE_DIR").map(PathBuf::from))
        .or_else(|| env::home_dir().map(|p| p.join(".t3-rust")))
        .context("Choose --base-dir")?;
    let api = Client {
        profile,
        json: args.json,
    };
    match args.action.unwrap_or_else(|| Command::App {
        path: args.path.unwrap_or_else(|| ".".into()),
    }) {
        Command::Serve {
            path,
            port,
            lan,
            host,
            allow_root,
            web_dir,
            import_t3,
        } => {
            t3_server::launch_selected_release(&api.profile)?;
            let mut opts = Options::new(folder(&path)?, api.profile.clone());
            opts.lan = if lan {
                Some(std::net::Ipv4Addr::UNSPECIFIED)
            } else {
                host
            };
            opts.port = port;
            opts.roots = allow_root;
            opts.web = web_dir;
            opts.import_t3 = import_t3;
            let server = t3_server::start(opts).await?;
            api.print(
                &json!({"address":server.address.to_string(),"pairingUrl":server.pairing_url()}),
                || server.pairing_url().to_owned(),
            );
            let restart = server.wait_for_restart().await?;
            server.stop().await?;
            if restart {
                t3_server::launch_selected_release(&api.profile)?;
            }
        }
        Command::App { path } => api.desktop(&path).await?,
        Command::Connect {
            address,
            relay_url,
            action,
        } => api.connect(address, relay_url, action).await?,
        Command::Pair(input) => api.pair(input).await?,
        Command::Policy(action) => api.policy(action).await?,
        Command::Status => api.status().await?,
        Command::Service(action) => api.service(action).await?,
        Command::Up(flags) => api.up(flags).await?,
        Command::Update {
            version,
            nightly,
            apply,
            commit,
        } => {
            let result = if let Some(id) = commit {
                api.call("server.commitDesktopUpdate", json!({"requestId":id}))
                    .await?
            } else {
                api.call("server.updateServer",json!({"targetVersion":version,"channel":if nightly{"nightly"}else{"latest"},"stageOnly":!apply})).await?
            };
            api.data(&result);
        }
        Command::Triage => {
            let result = api
                .call(
                    "server.prepareTriage",
                    json!({"client":{"surface":"cli","appVersion":env!("CARGO_PKG_VERSION")}}),
                )
                .await?;
            api.print(&result, || s(&result, "prompt").to_owned());
        }
        Command::Doctor => {
            let config = api.call("server.getConfig", json!({})).await?;
            let providers=rows(&config,"providers").iter().map(|p|json!({"name":p["displayName"],"installed":p["installed"],"status":p["status"]})).collect::<Vec<_>>();
            api.data(&json!({"host":api.call("host.status",json!({})).await?,"providers":providers,"resources":api.call("server.getHostResources",json!({})).await?,
                "sourceControl":api.call("server.discoverSourceControl",json!({})).await?}));
        }
        Command::Feedback {
            command,
            kind,
            subject,
            expected,
            actual,
            workaround,
        } => {
            let result = if let Some(Feedback::List { limit }) = command {
                api.call("desktop.feedback.list", json!({"limit":limit}))
                    .await?["reports"]
                    .clone()
            } else {
                let body = json!({"kind":kind.context("Provide --kind")?,"subject":subject.context("Provide --subject")?,
                    "expected":expected.context("Provide --expected")?,"actual":actual.context("Provide --actual")?,"workaround":workaround});
                api.call("desktop.feedback.submit", body).await?
            };
            api.data(&result);
        }
        Command::Project(cmd) => api.project(cmd).await?,
        Command::Thread(cmd) => return api.thread(cmd).await,
        Command::Workflow(cmd) => api.workflow(cmd).await?,
        Command::Trace(Trace::Summary { limit, since }) => {
            let data = api
                .call(
                    "server.getTraceDiagnostics",
                    json!({"limit":limit,"since":since}),
                )
                .await?;
            api.data(&data);
        }
    }
    Ok(ExitCode::SUCCESS)
}
