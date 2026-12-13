//! Trusted in-process API for Rust windows. The optional connection listener
//! serves the same workspace only when enabled by a local user.
use crate::db::records;
use crate::{
    Options, Shared, auth,
    server::{Startup, open_host},
    worker,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use serde_json::json;
use std::path::PathBuf;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct Workspace(pub(crate) Shared);

impl Workspace {
    pub fn initial(&self) -> Value {
        let mut info = self.0.database.initial.clone();
        if self.0.origin.is_empty()
            && self.0.database.deferred_archive.is_none()
            && let Ok(window) = self.window_state()
            && let Some(id) = window["thread"].as_str()
            && let Ok(detail) = self.0.database.detail(id)
        {
            let selected = &detail["projection"]["thread"];
            if selected["projectId"] == info["bootstrapProjectId"]
                && selected["archivedAt"].is_null()
            {
                info["bootstrapThreadId"] = json!(id);
            }
        }
        info
    }

    /// The first empty editor isn't a request to forget a valid saved tab.
    /// Recheck only its membership; an archive view may omit active rows.
    pub fn retain_deferred_selection(&self, project: &str, saved: &Value) -> bool {
        let db = &self.0.database;
        let Some(stamp) = db.deferred_archive.as_ref().and_then(Value::as_str) else {
            return false;
        };
        let Some(thread) = saved["thread"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        if !self.0.origin.is_empty()
            || db.initial["bootstrapProjectId"] != project
            || db.initial["cwd"] != saved["cwd"]
        {
            return false;
        }
        db.read(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM threads t JOIN projects p ON p.id=t.project
             WHERE t.id=?1 AND t.project=?2 AND p.data->>'archivedAt'=?3
             AND p.data->>'deletedAt' IS NULL AND t.summary->>'deletedAt' IS NULL
             AND t.summary->>'archivedAt' IS NULL)",
                (thread, project, stamp),
                |row| row.get(0),
            )?)
        })
        .unwrap_or(false)
    }

    /// Local window preferences never cross the RPC boundary. Store all dirty
    /// drafts together so a switch or a crash doesn't replace another thread.
    pub fn window_state(&self) -> Result<Value> {
        Ok(self
            .0
            .database
            .record("desktop", "window")?
            .unwrap_or_else(|| json!({})))
    }
    pub fn save_window_state(&self, value: Value) -> Result<()> {
        ensure!(
            value.is_object() && value.to_string().len() <= 16 * 1024 * 1024,
            "Window data too large"
        );
        self.0.database.put("desktop", "window", &value)
    }

    pub fn suggestion_changes(&self) -> watch::Receiver<u64> {
        self.0.suggestions.subscribe()
    }
    pub fn prompt_suggestion(&self, thread: &str, run: &str) -> Option<String> {
        self.0.suggestions.lookup(thread, run)?["text"]
            .as_str()
            .map(str::to_owned)
    }
    pub fn focus_requests(&self) -> watch::Receiver<Option<String>> {
        self.0.focus.subscribe()
    }

    pub fn relay_progress(&self) -> watch::Receiver<Value> {
        self.0.connect.progress()
    }
    pub fn device_changes(&self) -> watch::Receiver<u64> {
        self.0.devices.changes()
    }
    pub async fn device_frame(&self, input: &Value) -> Result<Vec<u8>> {
        crate::device::frame(&self.0, input).await
    }
    pub fn access_changes(&self) -> watch::Receiver<u64> {
        self.0.auth.changes.subscribe()
    }

    pub fn terminal_changes(&self) -> watch::Receiver<()> {
        self.0.terminals.output.subscribe()
    }

    pub fn config_changes(&self) -> watch::Receiver<i64> {
        self.0.database.config_changes.subscribe()
    }

    pub fn revisions(&self) -> watch::Receiver<i64> {
        self.0.database.changes.subscribe()
    }

    /// Called only after a user selects a directory with the OS file dialog.
    /// There is deliberately no HTTP or RPC method to expand the allowlist.
    pub async fn open_folder(&self, path: PathBuf) -> Result<Value> {
        let host = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let dir = path.canonicalize()?;
            ensure!(dir.is_dir() && dir != host.state, "Not a project folder");
            host.roots.check_project_path(&dir)?;
            let project = host.database.ensure_project(&dir, None)?;
            host.database.put(
                "desktop.roots",
                dir.to_str().context("Expected a UTF-8 folder")?,
                &json!(dir),
            )?;
            host.roots.allow_selected(dir)?;
            Ok(project)
        })
        .await?
    }

    /// Only the selected, canonical candidate shown by the native import
    /// dialog may add a project. The RPC import accepts existing IDs only.
    pub async fn import_folder_history(&self, selection: Value) -> Result<Value> {
        ensure!(
            self.0.origin.is_empty(),
            "Select a project in the desktop application"
        );
        let path = PathBuf::from(crate::required(&selection, "path")?);
        let host = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let target = path.canonicalize()?;
            ensure!(
                target == path && target.is_dir() && !target.starts_with(&host.state),
                "Select the project again"
            );
            if let Some(home) = std::env::home_dir() {
                let live = home.join(".t3/userdata");
                ensure!(
                    !target.starts_with(live.canonicalize().unwrap_or(live)),
                    "Choose a project outside application data"
                );
            }
            let project = if let Some(id) = selection["projectId"].as_str() {
                ensure!(
                    host.project(id)?["workspaceRoot"] == selection["path"],
                    "Project directory changed"
                );
                id.to_string()
            } else {
                let created = host.database.ensure_project(&target, None)?;
                crate::required(&created, "projectId")?.to_owned()
            };
            host.database.put(
                "desktop.roots",
                target.to_str().context("Invalid folder")?,
                &json!(target),
            )?;
            host.roots.allow_selected(target.clone())?;
            let mut report = host.sessions_api(
                "agentSessions.import",
                &json!({"projectId":project,"expectedWorkspaceRoot":target}),
            )?;
            report["projectId"] = json!(project);
            report["path"] = json!(target);
            Ok(report)
        })
        .await?
    }

    /// A folder picked in the native dialog can receive a named clone. This
    /// does not grant read access to sibling files in the destination parent.
    pub fn select_clone_parent(&self, path: PathBuf) -> Result<PathBuf> {
        ensure!(self.0.origin.is_empty(), "Choose folders on the desktop");
        let dir = path.canonicalize()?;
        ensure!(
            dir.is_dir() && !dir.starts_with(&self.0.state),
            "Choose a project folder outside application data"
        );
        if let Some(home) = std::env::home_dir() {
            let live = home.join(".t3/userdata");
            ensure!(
                !dir.starts_with(live.canonicalize().unwrap_or(live)),
                "Choose a project folder outside application data"
            );
        }
        self.0.database.put(
            "desktop.clone-parents",
            dir.to_str().context("Invalid folder")?,
            &json!(dir),
        )?;
        Ok(dir)
    }

    pub fn forget_folder(&self, path: &std::path::Path) -> Result<bool> {
        self.0.database.delete(
            "desktop.roots",
            path.to_str().context("Expected a UTF-8 folder")?,
        )
    }

    pub async fn track_folder(&self, input: Value) -> Result<Value> {
        let host = self.0.clone();
        tokio::task::spawn_blocking(move||{
            let dir=PathBuf::from(crate::required(&input,"path")?).canonicalize()?;
            ensure!(dir.is_dir()&&dir!=host.state,"Invalid folder");
            let name=dir.file_name().and_then(|n|n.to_str()).context("Choose a named folder")?;
            host.roots.allow_selected(dir.clone())?;
            let value=host.database.project_command(&host.roots,&json!({"type":"project.update",
                "commandId":input["commandId"],"projectId":input["projectId"],"trackFolders":[{"name":name,"path":dir}]}))?;
            host.database.put("desktop.roots",dir.to_str().context("Expected a UTF-8 folder")?,&json!(dir))?;
            Ok(value)
        }).await?
    }

    pub async fn attach_file(&self, path: PathBuf) -> Result<Value> {
        let host = self.0.clone();
        tokio::task::spawn_blocking(move || host.attach_file(&path)).await?
    }

    pub async fn call(&self, method: &str, input: Value) -> Result<Value> {
        ensure!(!self.0.shutdown.is_cancelled(), "Workspace closed");
        let host = self.0.clone();
        if matches!(
            method,
            "server.refreshProviders" | "provider.uploadFeedback" | "provider.consumeResetCredit"
        ) {
            return crate::setup::operations::request(&host, method, &input, true).await;
        }
        if method == "desktop.exportAttachment" {
            return tokio::task::spawn_blocking(move || -> Result<Value> {
                let key = crate::required(&input, "attachmentId")?;
                let (file, record) = host.attachment(key)?;
                ensure!(
                    !file.is_symlink() && file.is_file(),
                    "Attachment unavailable"
                );
                let target = std::path::Path::new(crate::required(&input, "path")?);
                let parent = target
                    .parent()
                    .context("Missing destination")?
                    .canonicalize()?;
                ensure!(
                    !parent.starts_with(&host.state),
                    "Choose a destination outside the T3 profile"
                );
                let mut src = std::fs::File::open(file)?;
                let mut temp = tempfile::NamedTempFile::new_in(&parent)?;
                let size = std::io::copy(&mut src, &mut temp)?;
                ensure!(record["sizeBytes"] == size, "Attachment changed");
                temp.as_file_mut().sync_all()?;
                temp.persist(target)?;
                Ok(json!(true))
            })
            .await?;
        }
        if method.starts_with("desktop.connect.") {
            return crate::cloud::request(&host, method, &input).await;
        }
        if matches!(
            method,
            "cloud.getRelayClientStatus" | "cloud.installRelayClient"
        ) {
            return crate::cloud::relay_request(&host, method, None).await;
        }
        if method.starts_with("device.") || method.starts_with("desktop.device.") {
            return crate::device::request(&host, method, &input, None).await;
        }
        if method.starts_with("preview.") || method.starts_with("desktop.browser.") {
            return crate::preview::request(&host, method, &input, None).await;
        }
        if method == "server.checkOtlpEndpoint" {
            return Ok(crate::diagnostics::telemetry::check(&host, &input).await);
        }
        if matches!(method, "server.updateServer" | "server.commitDesktopUpdate") {
            return crate::diagnostics::distribution::request(
                &host, method, &input, "desktop", None,
            )
            .await;
        }
        if method == "server.getNpmRelease" {
            return crate::diagnostics::update::release(&host, &input).await;
        }
        if method.starts_with("desktop.peer.") {
            return crate::peer::tools::desktop(&host, method, &input).await;
        }
        if method.starts_with("peerLinks.") || method.starts_with("threadHandoff.") {
            return crate::peer::request(&host, method, &input, None, None).await;
        }
        if method.contains("AcpRegistry") {
            return crate::setup::acp::request(&host, method, &input, "desktop").await;
        }
        if matches!(method, "provider.auth.start" | "provider.auth.subscribe") {
            crate::setup::acp::discover(&host, &input).await?;
        }
        if method == "server.updateProvider" {
            return crate::setup::update_provider(&host, &input, "desktop").await;
        }
        if method == "desktop.listener" {
            return crate::server::listen(&host, &input).await;
        }
        if let Some(operation) = method.strip_prefix("desktop.access.") {
            let mut result = host.auth.action(&host, None, operation, &input)?;
            result["origin"] = json!(host.connection_origin());
            return Ok(result);
        }
        if method == "desktop.webhooks" {
            return crate::schedule::listener::configure(&host, &input).await;
        }
        let method = method.to_owned();
        tokio::task::spawn_blocking(move || {
            if method.starts_with("desktop.feedback.") {
                host.feedback_local(&method, &input)
            } else if method == "server.getConfig" {
                let mut config = host.config()?;
                config["feedbackDestination"] =
                    json!(crate::feedback::endpoint().map(|v| v.origin().ascii_serialization()));
                Ok(config)
            } else if method == "desktop.pullRequestFiles" {
                host.pr_diff_files(&input)
            } else if method == "desktop.customShortcuts" {
                host.custom_shortcuts()
            } else if method == "desktop.terminals" {
                host.local_terminals(&input)
            } else if method == "terminal.observe" {
                host.observe_terminal(&input)
            } else {
                host.request(&method, &input)
            }
        })
        .await?
    }
}

pub struct NativeHost {
    workspace: Workspace,
    workers: Option<JoinHandle<()>>,
}

impl NativeHost {
    pub fn default_project(state: &std::path::Path) -> Result<PathBuf> {
        crate::policy::check_client("desktop")?;
        Self::control_project(state)
    }

    // A CLI owner can inspect/unlink Connect even on web-only deployments.
    pub(crate) fn control_project(state: &std::path::Path) -> Result<PathBuf> {
        crate::policy::current()?;
        crate::server::prepare(state)?;
        let state = state.canonicalize()?;
        let db = state.join("t3-code.sqlite");
        if db.is_file() {
            let conn = rusqlite::Connection::open_with_flags(
                &db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            if conn.table_exists(None, "records")? {
                let selected = records::read(&conn, "desktop", "window")?.unwrap_or_default();
                let remembered = records::list(&conn, "desktop.roots")?;
                for path in selected["cwd"]
                    .as_str()
                    .filter(|p| remembered.iter().any(|v| v == p))
                    .into_iter()
                    .chain(remembered.iter().filter_map(Value::as_str))
                {
                    let path = PathBuf::from(path);
                    if path.is_dir() && path.canonicalize().is_ok_and(|p| p == path) {
                        return Ok(path);
                    }
                }
            }
        }
        let default = state.join("projects/Workspace");
        ensure!(
            !default.is_symlink(),
            "Workspace must not be a symbolic link"
        );
        std::fs::create_dir_all(&default)?;
        Ok(default)
    }

    pub async fn start(options: Options) -> Result<Self> {
        Self::start_window(Startup::Direct(options)).await
    }

    /// An ordinary reopen, never an explicit folder or a history import.
    pub async fn restore_window(state: PathBuf, roots: Vec<PathBuf>) -> Result<Self> {
        let mut options = Options::new(Self::default_project(&state)?, state);
        options.roots = roots;
        Self::start_window(Startup::RestoreWindow(options)).await
    }

    async fn start_window(options: Startup) -> Result<Self> {
        crate::policy::check_client("desktop")?;
        let host = tokio::task::spawn_blocking(move || -> Result<Shared> {
            let host = open_host(
                options,
                String::new(),
                &auth::secret(),
                0,
                CancellationToken::new(),
            )?;
            // This grant is desktop-only. Running the network server against
            // the same profile never widens its explicitly chosen folder list.
            let dir = &host.roots.project;
            host.database.put(
                "desktop.roots",
                dir.to_str().context("Expected a UTF-8 folder")?,
                &json!(dir),
            )?;
            for folder in host.database.list("desktop.roots")? {
                if let Some(path) = folder.as_str() {
                    let path = PathBuf::from(path);
                    if path.is_absolute()
                        && path.is_dir()
                        && path.canonicalize().is_ok_and(|p| p == path)
                    {
                        let _ = host.roots.allow_selected(path);
                    }
                }
            }
            Ok(host)
        })
        .await??;
        if let Some(settings) = host.database.record("desktop", "webhook-listener")?
            && let Err(error) = crate::schedule::listener::configure(&host, &settings).await
        {
            eprintln!("{error}");
        }
        if let Some(settings) = host.database.record("desktop", "access-listener")?
            && let Err(error) = crate::server::listen(&host, &settings).await
        {
            eprintln!("{error}");
        }
        let workers = worker::supervise(host.clone())?;
        Ok(Self {
            workspace: Workspace(host),
            workers: Some(workers),
        })
    }
    pub fn workspace(&self) -> Workspace {
        self.workspace.clone()
    }

    fn cancel(&self) {
        self.workspace.0.shutdown.cancel();
    }

    pub async fn stop(mut self) -> Result<()> {
        self.cancel();
        self.workspace.0.hooks.stop().await;
        self.workspace.0.access.stop().await;
        if let Some(workers) = self.workers.take() {
            workers.await?;
        }
        Ok(())
    }
}

impl Drop for NativeHost {
    fn drop(&mut self) {
        self.cancel();
    }
}
