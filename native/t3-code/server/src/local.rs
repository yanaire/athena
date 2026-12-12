//! Host scripts talk to the owning process over a private local socket.
//! The socket is never reachable from HTTP, a paired session or another
//! machine. A request has one bounded JSON frame and one reply.
use crate::{Shared, Workspace, required};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const ADDRESS: &str = "local-control.json";
const MAX: usize = 8 * 1024 * 1024;

async fn send<W: AsyncWrite + Unpin>(stream: &mut W, data: &Value) -> Result<()> {
    let raw = serde_json::to_vec(data)?;
    ensure!(raw.len() <= MAX, "Host message too large");
    stream.write_u32(raw.len() as u32).await?;
    stream.write_all(&raw).await?;
    stream.flush().await?;
    Ok(())
}
async fn read<R: AsyncRead + Unpin>(stream: &mut R) -> Result<Value> {
    let size = stream.read_u32().await? as usize;
    ensure!(size <= MAX, "Host message too large");
    let mut buffer = vec![0; size];
    stream.read_exact(&mut buffer).await?;
    Ok(serde_json::from_slice(&buffer)?)
}

pub async fn request(state: &Path, method: &str, input: Value) -> Result<Value> {
    let marker = state.join(ADDRESS);
    ensure!(!marker.is_symlink(), "Unexpected local address");
    let meta = marker
        .metadata()
        .context("Start the T3 Code desktop app or t3 serve with the same --base-dir")?;
    ensure!(
        meta.is_file() && meta.len() < 4096,
        "Invalid T3 Code control address"
    );
    let info: Value = serde_json::from_slice(&fs::read(&marker)?)?;
    let name = required(&info, "endpoint")?;
    #[cfg(unix)]
    let mut stream = {
        use std::os::unix::fs::MetadataExt;
        let stream = tokio::net::UnixStream::connect(name)
            .await
            .context("T3 Code is not running for this profile")?;
        ensure!(
            stream.peer_cred()?.uid() == meta.uid(),
            "The local endpoint belongs to another user"
        );
        stream
    };
    #[cfg(windows)]
    let mut stream = tokio::net::windows::named_pipe::ClientOptions::new().open(name)?;
    send(
        &mut stream,
        &json!({"method":method,"input":input,"nonce":info["nonce"]}),
    )
    .await?;
    let result = tokio::time::timeout(
        Duration::from_secs(
            if method.starts_with("desktop.connect.") || method == "cloud.installRelayClient" {
                200
            } else {
                75
            },
        ),
        read(&mut stream),
    )
    .await??;
    if let Some(message) = result["error"].as_str() {
        bail!("{message}");
    }
    Ok(result["value"].clone())
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    host: Shared,
    nonce: String,
    started_at: String,
) -> Result<()> {
    use subtle::ConstantTimeEq;
    let message = tokio::time::timeout(Duration::from_secs(5), read(&mut stream)).await??;
    ensure!(
        bool::from(
            nonce
                .as_bytes()
                .ct_eq(required(&message, "nonce")?.as_bytes())
        ),
        "Invalid local client"
    );
    let method = required(&message, "method")?;
    let input = message["input"].clone();
    let api = Workspace(host.clone());
    let reply:Result<Value>=async{
        match method{
            "host.agentDevice"=>crate::device::execute(&host,&input).await,
            "host.managedChatGpt"=>crate::setup::chatgpt::broker::access(&host,&input).await,
            "host.service-state"=>Ok(json!({"service":host.always_on,"origin":host.connection_origin(),
                "owner":if host.always_on{"service"}else if host.origin.is_empty(){"desktop"}else{"foreground"},
                "idle":crate::diagnostics::distribution::idle(&host).is_ok()})),
            "host.pair"=>crate::network::pair(&host,&input).await,
            "host.status"=>Ok(json!({"environment":host.environment(),"origin":host.origin,"profile":host.state,
                "listener":host.connection_origin(),"lanOrigins":host.network.lan,
                "startedAt":started_at,"managedPolicy":crate::policy::loaded()?,
                "pid":std::process::id(),"project":host.roots.project,"native":host.origin.is_empty()})),
            "host.openFolder"=>api.open_folder(required(&input,"path")?.into()).await,
            "host.trackFolder"=>api.track_folder(input).await,
            "host.focus"=>{
                let key=required(&input,"threadId")?;
                host.database.detail(key)?;
                host.focus.send_replace(Some(key.to_owned()));
                Ok(Value::Null)
            }
            "host.wait"=>{
                let key=required(&input,"threadId")?;
                let message=required(&input,"messageId")?;
                let mut changes=api.revisions();
                let poll=async{
                    loop{
                        changes.borrow_and_update();
                        let p=api.call("orchestration.getThreadProjection",json!({"threadId":key})).await?;
                        let run=p["runs"].as_array().into_iter().flatten().find(|r|r["userMessageId"]==message).context("Requested message was removed")?;
                        if run["completedAt"].is_string()||run["status"]=="waiting"||p["runtimeRequests"].as_array().into_iter().flatten().any(|v|v["status"]=="pending")||
                            p["turnItems"].as_array().into_iter().flatten().any(|v|v["secretStatus"]=="pending"||v["linkStatus"]=="pending"){
                            let text=p["messages"].as_array().into_iter().flatten().rev().find(|m|m["runId"]==run["id"]&&m["role"]=="assistant").map(|m|&m["text"]);
                            return Ok(json!({"threadId":key,"runId":run["id"],"status":if run["completedAt"].is_null(){json!("waiting")}else{run["status"].clone()},"reply":text}));
                        }
                        changes.changed().await?;
                    }
                };
                tokio::time::timeout(Duration::from_secs(45),poll).await.unwrap_or_else(|_|Ok(json!({"pending":true})))
            }
            "desktop.connect.login-start"|"desktop.connect.login-check"|"desktop.connect.login-abort"|
            "desktop.connect.link"|"desktop.connect.disconnect"|"desktop.connect.publish"|"desktop.connect.logout"|
            "desktop.connect.overview"|"desktop.connect.enroll"|"desktop.connect.cancel"|"desktop.connect.poll"|
            "desktop.connect.reachability"|"desktop.connect.unlink"|"cloud.installRelayClient"|"cloud.getRelayClientStatus"|
            "server.updateServer"|"server.commitDesktopUpdate"|"server.prepareTriage"|"server.getNpmRelease"|"server.checkOtlpEndpoint"|"server.getConfig"|"server.getTraceDiagnostics"|"server.getHostResources"|"server.getSettings"|
            "server.updateSettings"|"orchestration.subscribeShell"|"orchestration.getThreadProjection"|
            "orchestration.dispatchCommand"|"orchestration.launchThread"|"projects.mutate"|
            "server.discoverSourceControl"=>api.call(method,input).await,
            name if name.starts_with("workflows.")||name.starts_with("scheduledTasks.")||name.starts_with("desktop.feedback.")=>api.call(method,input).await,
            _=>bail!("Unsupported host command"),
        }
    }.await;
    let reply = match reply {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error.to_string()}),
    };
    if reply.to_string().len() > MAX {
        return send(&mut stream, &json!({"error":"Host response exceeds 8 MiB"})).await;
    }
    tokio::time::timeout(Duration::from_secs(10), send(&mut stream, &reply)).await??;
    Ok(())
}

pub(crate) fn bind(host: Shared) -> Result<impl std::future::Future<Output = ()> + Send + 'static> {
    #[cfg(unix)]
    let dir = {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("t3-code-")
            .tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        dir
    };
    #[cfg(unix)]
    let endpoint = dir
        .path()
        .join("control.sock")
        .to_string_lossy()
        .into_owned();
    #[cfg(unix)]
    let listener = tokio::net::UnixListener::bind(&endpoint)?;
    #[cfg(windows)]
    let endpoint = format!(r"\\.\pipe\t3-code-{}", crate::id());
    #[cfg(windows)]
    let mut pipe = tokio::net::windows::named_pipe::ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .create(&endpoint)?;
    let started_at = crate::now();
    let nonce = crate::auth::secret();
    let marker = host.state.join(ADDRESS);
    let mut tmp = tempfile::NamedTempFile::new_in(&host.state)?;
    tmp.write_all(
        json!({"endpoint":endpoint,"nonce":nonce})
            .to_string()
            .as_bytes(),
    )?;
    tmp.persist(&marker)?;
    #[cfg(unix)]
    let uid = {
        use std::os::unix::fs::MetadataExt;
        marker.metadata()?.uid()
    };
    Ok(async move {
        #[cfg(unix)]
        let _dir_guard = dir;
        let result: Result<()> = async {
            let mut connections = tokio::task::JoinSet::new();
            while !host.shutdown.is_cancelled() {
                let accept = async {
                    #[cfg(unix)]
                    {
                        listener.accept().await.map(|(s, _)| s)
                    }
                    #[cfg(windows)]
                    {
                        pipe.connect().await?;
                        let next = tokio::net::windows::named_pipe::ServerOptions::new()
                            .reject_remote_clients(true)
                            .create(&endpoint)?;
                        std::io::Result::Ok(std::mem::replace(&mut pipe, next))
                    }
                };
                tokio::select! {
                    biased;
                    _=host.shutdown.cancelled()=>break,
                    _=connections.join_next(),if !connections.is_empty()=>{},
                    connected=accept,if connections.len()<64=>{
                        let stream=connected?;
                        #[cfg(unix)]
                        if stream.peer_cred()?.uid()!=uid{continue;}
                        connections.spawn(handle(stream,host.clone(),nonce.clone(),started_at.clone()));
                    }
                }
            }
            connections.shutdown().await;
            Ok(())
        }
        .await;
        let _ = fs::remove_file(&marker);
        if let Err(e) = result {
            eprintln!("Local T3 command socket unavailable: {e}");
        }
    })
}

/// Connect login also works before the first server start. Use the active
/// owner's socket first. If the profile is offline, take the same exclusive
/// file lock and run only the requested Connect operation. No workers,
/// providers, stored schedules or network listeners are started here.
pub struct ConnectControl {
    path: std::path::PathBuf,
    offline: Option<Workspace>,
}
impl ConnectControl {
    pub async fn open(path: &Path) -> Result<Self> {
        crate::policy::current()?;
        if path.join(ADDRESS).try_exists()? {
            match request(path, "host.status", json!({})).await {
                Ok(_) => {
                    return Ok(Self {
                        path: path.to_owned(),
                        offline: None,
                    });
                }
                Err(e)
                    if e.downcast_ref::<std::io::Error>().is_some_and(|err| {
                        matches!(
                            err.kind(),
                            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                        )
                    }) => {}
                Err(e) => return Err(e),
            }
        }
        let project = crate::NativeHost::control_project(path)?;
        let host = crate::server::open_control(
            crate::Options::new(project, path.to_owned()),
            String::new(),
            &crate::auth::secret(),
            0,
            tokio_util::sync::CancellationToken::new(),
        )?;
        Ok(Self {
            path: path.to_owned(),
            offline: Some(Workspace(host)),
        })
    }
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        ensure!(
            method.starts_with("desktop.connect.")
                || matches!(
                    method,
                    "cloud.installRelayClient" | "cloud.getRelayClientStatus"
                ),
            "Expected a Connect operation"
        );
        if let Some(ws) = &self.offline {
            ws.call(method, params).await
        } else {
            request(&self.path, method, params).await
        }
    }
}
impl Drop for ConnectControl {
    fn drop(&mut self) {
        if let Some(offline) = &self.offline {
            offline.0.shutdown.cancel();
        }
    }
}

// The same framing and host.status dispatch used by the private local
// socket, also testable on builders that cannot bind filesystem sockets.
#[cfg(all(test, debug_assertions, t3_dev_policy))]
pub(crate) async fn check_managed_status(host: &Shared) -> Result<()> {
    let (server, mut client) = tokio::io::duplex(4096);
    let nonce = crate::auth::secret();
    let started = crate::now();
    let (_, reply) = tokio::try_join!(
        handle(server, host.clone(), nonce.clone(), started.clone()),
        async {
            send(
                &mut client,
                &json!({"method":"host.status","input":{},"nonce":nonce}),
            )
            .await?;
            read(&mut client).await
        }
    )?;
    let status = &reply["value"];
    assert_eq!(status["pid"], std::process::id());
    assert_eq!(status["startedAt"], started);
    let id = status
        .get("managedPolicy")
        .context("Host omitted the loaded policy")?;
    assert_eq!(id, &crate::policy::inspect(None)?["managedPolicy"]);
    if let Some(policy) = crate::policy::active() {
        assert_eq!(id.as_object().unwrap().len(), 3);
        assert_eq!(id["organization"], policy.summary["organization"]);
        assert_eq!(id["source"], policy.path.to_string_lossy().as_ref());
        assert_eq!(id["fingerprint"].as_str().unwrap().len(), 12);
    } else {
        assert!(id.is_null());
    }
    Ok(())
}
