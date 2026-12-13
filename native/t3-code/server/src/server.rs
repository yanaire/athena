use crate::{
    Host, Options, Shared, WIRE, assets, auth, config, db::Database, files::Roots, rpc, snapshots,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query, Request, State, WebSocketUpgrade},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, net::SocketAddr, path::Path, sync::Arc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower_http::services::{ServeDir, ServeFile};

#[cfg(test)]
mod bounded_read_tests;
#[cfg(test)]
mod history_tests;
#[cfg(all(test, debug_assertions, t3_dev_policy))]
mod managed_tests;
#[cfg(test)]
mod project_order_tests;

pub struct LocalServer {
    pub address: SocketAddr,
    url: String,
    workspace: crate::Workspace,
    cancel: CancellationToken,
    handle: Option<JoinHandle<std::io::Result<()>>>,
}

impl LocalServer {
    /// Direct local access for the enclosing native application only.
    pub fn workspace(&self) -> crate::Workspace {
        self.workspace.clone()
    }

    /// This URL contains a single-use local login. Do not store it in logs.
    pub fn pairing_url(&self) -> &str {
        &self.url
    }

    pub async fn stop(mut self) -> Result<()> {
        self.cancel.cancel();
        if let Some(handle) = self.handle.take() {
            handle.await??;
        }
        Ok(())
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

// Resolve every existing ancestor *before* creating anything. A path below
// a symlink, or an as-yet nonexistent child of a live install, is still live.
pub(crate) fn prepare(path: &Path) -> Result<()> {
    let absolute = std::path::absolute(path)?;
    ensure!(
        !absolute
            .components()
            .any(|part| part == std::path::Component::ParentDir),
        "Use a profile path without parent directory segments"
    );
    let ancestor = absolute
        .ancestors()
        .find(|p| p.exists())
        .context("Invalid profile path")?;
    let target = ancestor
        .canonicalize()?
        .join(absolute.strip_prefix(ancestor)?);
    if let Some(home) = std::env::home_dir() {
        let live = home.join(".t3/userdata");
        let canonical = live
            .canonicalize()
            .unwrap_or_else(|_| home.canonicalize().unwrap_or(home).join(".t3/userdata"));
        ensure!(
            !absolute.starts_with(&live) && !target.starts_with(&canonical),
            "Choose a separate T3 Code profile"
        );
    }
    ensure!(
        !target.join("statev2.sqlite").try_exists()?,
        "Choose a separate T3 Code profile"
    );
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&target)?;
    for name in [
        "worktrees",
        "projects",
        "scratch",
        "logs",
        "attachments",
        "private-inputs",
        "workflows",
        "managed",
        "provider-setup",
        "browser",
        "speech",
        "speech/cache",
        "triage",
        "host.lock",
        "master.key",
        "t3-code.sqlite",
        "t3-code.sqlite-wal",
        "t3-code.sqlite-shm",
    ] {
        ensure!(
            !target.join(name).is_symlink(),
            "Profile entries must not be symbolic links"
        );
    }
    for dir in [
        "worktrees",
        "projects",
        "scratch",
        "logs",
        "attachments",
        "private-inputs",
        "speech",
        "speech/cache",
    ] {
        builder.create(target.join(dir))?;
    }
    Ok(())
}

// Existing CLI, service, import and explicit-folder callers keep their startup
// contract. Only a local desktop with no project argument restores a window.
pub(crate) enum Startup {
    Direct(Options),
    RestoreWindow(Options),
}

impl From<Options> for Startup {
    fn from(options: Options) -> Self {
        Self::Direct(options)
    }
}

pub(crate) fn open_host(
    opts: impl Into<Startup>,
    origin: String,
    token: &str,
    port: u16,
    shutdown: CancellationToken,
) -> Result<Shared> {
    let host = open_control(opts, origin, token, port, shutdown)?;
    host.recover()?;
    let _ = host.refresh_identities();
    crate::forge::clones::recover(&host)?;
    Ok(host)
}

/// An offline control command may update Connect settings but must not run
/// startup recovery on interrupted agent turns, imports or pending clones.
pub(crate) fn open_control(
    startup: impl Into<Startup>,
    origin: String,
    token: &str,
    port: u16,
    shutdown: CancellationToken,
) -> Result<Shared> {
    crate::policy::current()?;
    let (opts, restoring) = match startup.into() {
        Startup::Direct(opts) => (opts, false),
        Startup::RestoreWindow(opts) => (opts, true),
    };
    prepare(&opts.state)?;
    let state = opts.state.canonicalize()?;
    let mut folders = opts.roots;
    folders.extend(["worktrees", "projects", "scratch"].map(|name| state.join(name)));
    let roots = Roots::new(&opts.project, &folders, &state)?;
    let database = Database::open(
        &state,
        &roots,
        &config::selection(),
        opts.import_t3.as_deref(),
        restoring && origin.is_empty() && opts.import_t3.is_none(),
    )?;
    let auth = auth::Auth::new(&database, token, port)?;
    let host = Arc::new(Host {
        network: Default::default(),
        always_on: opts.always_on,
        voice: Default::default(),
        connect: Default::default(),
        suggestions: Default::default(),
        devices: Default::default(),
        preview: Default::default(),
        remote: Default::default(),
        link_answers: Default::default(),
        setup: Default::default(),
        apps: Default::default(),
        gateway: Default::default(),
        forge: Default::default(),
        focus: tokio::sync::watch::channel(None).0,
        workflows: Default::default(),
        hooks: Default::default(),
        access: Default::default(),
        roots,
        state,
        database,
        grants: Default::default(),
        auth,
        origin,
        shutdown,
        terminals: Default::default(),
        jobs: tokio::sync::Notify::new(),
        diagnostics: Default::default(),
        config_lock: Default::default(),
        git_lock: Default::default(),
        worktree_lock: Default::default(),
    });
    crate::cloud::enforce_policy(&host)?;
    Ok(host)
}

fn routes() -> Router<Shared> {
    Router::new()
        .merge(crate::voice::routes())
        .merge(crate::guest::routes())
        .merge(crate::cloud::routes())
        .merge(crate::device::routes())
        .merge(crate::preview::routes())
        .merge(auth::oauth::routes())
        .merge(crate::mcp::remote::routes())
        .merge(crate::peer::routes())
        .route("/.well-known/t3/environment", get(descriptor))
        .route("/api/auth/session", get(auth::status))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/browser-session", post(auth::browser))
        .route("/api/auth/websocket-ticket", post(auth::ticket))
        .route("/api/auth/websocket-ticket/rpc", post(auth::ticket))
        .route("/api/auth/websocket-ticket/media", post(auth::ticket))
        .route("/api/auth/pairing-token", post(auth::access_action))
        .route("/api/auth/pairing-links/revoke", post(auth::access_action))
        .route("/api/auth/clients/revoke", post(auth::access_action))
        .route("/api/auth/clients/revoke-others", post(auth::access_action))
        .route(
            "/api/auth/connect-devices/approve",
            post(auth::access_action),
        )
        .route(
            "/api/auth/connect-devices/revoke",
            post(auth::access_action),
        )
        .route("/oauth/token", post(auth::exchange))
        .route("/api/assets/{token}/{name}", get(assets::view))
        .route("/api/attachments/upload/{token}", post(assets::upload))
        .route(
            "/api/observability/v1/traces",
            post(crate::diagnostics::telemetry::ingest)
                .layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
        )
        .route(
            "/api/hooks/{hook_id}/{token}",
            axum::routing::any(crate::schedule::webhook::receive),
        )
        .route("/api/projects", get(snapshots::projects))
        .route("/api/pull-requests/diff", post(snapshots::pull_diff))
        .route("/api/projects/mutate", post(snapshots::mutate))
        .route("/api/orchestration/shell", get(snapshots::shell))
        .route(
            "/api/orchestration/threads/{thread}",
            get(snapshots::thread),
        )
        .route(
            "/api/orchestration/threads/{thread}/bounded",
            get(snapshots::bounded),
        )
        .route(
            "/api/orchestration/threads/{thread}/history",
            get(snapshots::history),
        )
        .route(
            "/api/orchestration/threads/{thread}/transcript",
            get(snapshots::transcript),
        )
        .route("/ws", get(socket))
        .route(
            "/api/{*unhandled}",
            axum::routing::any(|| async { StatusCode::NOT_FOUND }),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
}

pub async fn start(opts: Options) -> Result<LocalServer> {
    // Check the requested reachability before binding even the private
    // socket, looking up a saved port or creating a profile.
    crate::network::check_listener(opts.lan)?;
    let port_file = opts.state.join("desktop.port");
    let port = if opts.persistent_port && opts.port == 0 && port_file.try_exists()? {
        let port = fs::read_to_string(&port_file)?.trim().parse::<u16>()?;
        ensure!(port > 0, "Invalid saved desktop port");
        port
    } else {
        opts.port
    };
    let listener = crate::network::loopback(port).await?;
    let address = listener.local_addr()?;
    let lan = crate::network::listeners(opts.lan, address.port()).await?;
    let origins = lan.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    let origin = format!("http://{address}");
    let token = auth::secret();
    let url = format!("{origin}/pair#token={token}");
    let cancel = CancellationToken::new();
    let shutdown = cancel.clone();
    let web = opts.web.clone();
    let host = tokio::task::spawn_blocking(move || -> Result<Shared> {
        let persist = opts.persistent_port;
        let mut host = open_host(opts, origin, &token, address.port(), shutdown)?;
        Arc::get_mut(&mut host)
            .context("Unexpected host reference")?
            .network
            .lan = origins;
        if persist && port == 0 {
            use std::io::Write;
            let mut file = std::fs::File::create_new(&port_file)?;
            writeln!(file, "{}", address.port())?;
            file.sync_all()?;
        }
        Ok(host)
    })
    .await??;
    let mut app = routes();
    if let Some(web) = web {
        let web = web.canonicalize().context("Unknown web asset directory")?;
        let index = web.join("index.html");
        ensure!(index.is_file(), "No index.html in the web asset directory");
        ensure!(
            !host.state.starts_with(&web),
            "The web directory must not contain the host profile"
        );
        app = app.fallback_service(ServeDir::new(web).fallback(ServeFile::new(index)));
    } else {
        app = app.merge(crate::web::routes());
    }
    let workspace = crate::Workspace(host.clone());
    let workers = crate::worker::supervise(host.clone())?;
    crate::network::restore(&host);
    let mut additional = tokio::task::JoinSet::new();
    for (base, socket) in lan {
        let app = app
            .clone()
            .layer(middleware::from_fn_with_state(
                host.clone(),
                move |State(host): State<Shared>, req: Request, next: Next| {
                    local_request(host, base.clone(), req, next)
                },
            ))
            .with_state(host.clone());
        let stop = cancel.clone();
        additional.spawn(async move {
            axum::serve(socket, app)
                .with_graceful_shutdown(stop.cancelled_owned())
                .await
        });
    }
    let app = app
        .layer(middleware::from_fn_with_state(host.clone(), local_only))
        .with_state(host);
    let stop = cancel.clone();
    let handle = tokio::spawn(async move {
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(stop.clone().cancelled_owned())
            .await;
        stop.cancel();
        let _ = workers.await;
        while let Some(served) = additional.join_next().await {
            served??;
        }
        result
    });
    Ok(LocalServer {
        address,
        url,
        workspace,
        cancel,
        handle: Some(handle),
    })
}

#[derive(Clone)]
pub(crate) struct Origin(pub String);

pub(crate) async fn local_only(State(host): State<Shared>, req: Request, next: Next) -> Response {
    let origin = if host.origin.is_empty() {
        host.hooks.origin().unwrap_or_default()
    } else {
        host.origin.clone()
    };
    local_request(host, origin, req, next).await
}

async fn local_request(host: Shared, origin: String, mut req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host_header = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let public = host_header
        .filter(|_| host.connection_origin().as_deref() == Some(origin.as_str()))
        .and_then(|name| {
            host.connect
                .hostname()
                .filter(|host| host == name)
                .or_else(|| host.network.matching(&origin, name))
        });
    let origin = public
        .as_ref()
        .map(|name| format!("https://{name}"))
        .unwrap_or(origin);
    // LAN mode still owns a private socket for service and relay control.
    // A remote-only policy does not implicitly enable a browser on that socket.
    if !host.origin.is_empty() && origin == host.origin && !crate::policy::client("local-browser") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let navigation = req.method() == axum::http::Method::GET
        && matches!(
            req.uri().path(),
            "/oauth/mcp/authorize"
                | "/api/voice/cloud/openrouter/callback"
                | "/pair"
                | "/guest"
                | "/"
        )
        && headers
            .get("sec-fetch-mode")
            .is_some_and(|h| h == "navigate");
    if origin.is_empty()
        || host_header != origin.split_once("://").map(|v| v.1)
        || headers
            .get(header::ORIGIN)
            .is_some_and(|h| h.as_bytes() != origin.as_bytes())
        || !navigation
            && headers
                .get("sec-fetch-site")
                .is_some_and(|h| h == "cross-site")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(session) = host.auth.authenticate(
        &host,
        headers,
        req.method().as_str(),
        &format!("{origin}{}", req.uri().path()),
    ) {
        req.extensions_mut().insert(session);
    }
    req.extensions_mut().insert(Origin(origin));
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    if public.is_some() {
        if let Some(raw) = headers
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            && !raw.contains("; Secure")
            && let Ok(value) = HeaderValue::from_str(&format!("{raw}; Secure"))
        {
            headers.insert(header::SET_COOKIE, value);
        }
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=86400"),
        );
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

// The upstream web bundle emits local spans even when the host has OTLP
// disabled. Acknowledge without reading, retaining or exporting any span.
async fn descriptor(State(host): State<Shared>) -> Json<Value> {
    Json(host.environment())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Upgrade {
    orchestration_protocol: Option<u64>,
    ws_ticket: Option<String>,
}

async fn socket(
    State(host): State<Shared>,
    Query(query): Query<Upgrade>,
    session: Option<Extension<auth::Session>>,
    lifetime: Option<Extension<CancellationToken>>,
    ws: WebSocketUpgrade,
) -> Response {
    if query.orchestration_protocol != WIRE["protocol"].as_u64() {
        return (StatusCode::UPGRADE_REQUIRED,Json(json!({"code":"orchestration_protocol_incompatible",
            "message":"This client requires orchestration protocol 2.","orchestrationProtocolVersion":2}))).into_response();
    }
    let Some(session) = host.auth.socket(session, query.ws_ticket.as_deref(), "rpc") else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let cancel = lifetime
        .map(|v| v.0)
        .unwrap_or_else(|| host.shutdown.clone());
    ws.max_message_size(8 * 1024 * 1024)
        .max_frame_size(8 * 1024 * 1024)
        .on_upgrade(move |socket| async move {
            tokio::select! {_=cancel.cancelled()=>{},_=rpc::serve(host,session,socket)=>{}}
        })
}

// The desktop listener never binds a wildcard address. A forwarded connection
// must use the literal loopback origin and must still present a session.
#[derive(Default)]
pub(crate) struct AccessListener {
    port: std::sync::atomic::AtomicU16,
    current: tokio::sync::Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}

impl Host {
    pub(crate) fn connection_origin(&self) -> Option<String> {
        if !self.origin.is_empty() {
            return Some(self.origin.clone());
        }
        let port = self.access.port.load(std::sync::atomic::Ordering::Acquire);
        (port != 0).then(|| format!("http://127.0.0.1:{port}"))
    }
}

impl AccessListener {
    pub(crate) async fn stop(&self) {
        let mut current = self.current.lock().await;
        self.port.store(0, std::sync::atomic::Ordering::Release);
        if let Some((stop, mut handle)) = current.take() {
            stop.cancel();
            if tokio::time::timeout(std::time::Duration::from_secs(2), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }
}

pub(crate) async fn listen(host: &Shared, input: &Value) -> Result<Value> {
    ensure!(
        host.origin.is_empty(),
        "Listener managed by the standalone server"
    );
    if input["enabled"] == false {
        host.database.delete("desktop", "access-listener")?;
        host.access.stop().await;
        host.auth.changes.send_modify(|v| *v = v.wrapping_add(1));
    } else if input["enabled"] == true {
        crate::policy::check_client("local-browser")?;
        let port = input["port"].as_u64().unwrap_or_default();
        ensure!(
            port == 0 || (1024..=65535).contains(&port),
            "Choose a port between 1024 and 65535"
        );
        let mut current = host.access.current.lock().await;
        ensure!(current.is_none(), "Listener already running");
        let socket = crate::network::loopback(port as u16).await?;
        let port = socket.local_addr()?.port();
        let base = format!("http://127.0.0.1:{port}");
        let stop = host.shutdown.child_token();
        let shutdown = stop.clone();
        let app = routes()
            .merge(crate::web::routes())
            .layer(Extension(stop.clone()))
            .layer(middleware::from_fn_with_state(
                host.clone(),
                move |State(host): State<Shared>, req: Request, next: Next| {
                    local_request(host, base.clone(), req, next)
                },
            ))
            .with_state(host.clone());
        host.database.put(
            "desktop",
            "access-listener",
            &json!({"enabled":true,"port":port}),
        )?;
        host.access
            .port
            .store(port, std::sync::atomic::Ordering::Release);
        let task = tokio::spawn(async move {
            if axum::serve(socket, app)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await
                .is_err()
            {
                eprintln!("Desktop listener stopped unexpectedly");
            }
        });
        *current = Some((stop, task));
        crate::network::restore(host);
        host.auth.changes.send_modify(|v| *v = v.wrapping_add(1));
    }
    Ok(json!({"origin":host.connection_origin()}))
}
