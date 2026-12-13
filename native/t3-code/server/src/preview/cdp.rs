//! A private Chromium instance per browser profile. On Unix the browser
//! uses inherited pipes. No debugging port or user Chrome profile is used.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const LIMIT: usize = 40 * 1024 * 1024;
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

pub(crate) fn executable() -> Option<PathBuf> {
    env::var_os("T3_RUST_BROWSER")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .or_else(|| {
            [
                "chromium",
                "chromium-browser",
                "google-chrome",
                "google-chrome-stable",
                "chrome",
                "msedge",
            ]
            .iter()
            .find_map(|name| crate::config::executable(name))
        })
        .or_else(|| {
            [
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
                "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            ]
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        })
}

struct Guard {
    process: Child,
    _profile: Option<TempDir>,
}
impl Drop for Guard {
    fn drop(&mut self) {
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            crate::process::end(&mut self.process);
        }
    }
}

pub struct Browser {
    commands: mpsc::Sender<Vec<u8>>,
    next: AtomicU64,
    inflight: Pending,
    pub events: broadcast::Sender<Arc<Value>>,
    pub dead: CancellationToken,
    child: Mutex<Option<Guard>>,
    pub downloads: TempDir,
}
pub struct Page {
    pub browser: Arc<Browser>,
    pub session: String,
    pub target: String,
}

struct Ticket(u64, Pending);
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Ok(mut calls) = self.1.lock() {
            calls.remove(&self.0);
        }
    }
}

impl Browser {
    pub async fn launch(persistent: Option<&Path>, offline: bool) -> Result<Arc<Self>> {
        let exe = executable().context("Install Chrome or Chromium or set T3_RUST_BROWSER")?;
        let temporary = if persistent.is_none() {
            Some(tempfile::Builder::new().prefix("t3-browser-").tempdir()?)
        } else {
            None
        };
        let data = persistent
            .or_else(|| temporary.as_ref().map(TempDir::path))
            .unwrap();
        ensure!(!data.is_symlink(), "Invalid browser directory");
        fs::create_dir_all(data)?;
        let path = data.canonicalize()?;
        let mut cmd = Command::new(exe);
        crate::process::isolate(&mut cmd);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .current_dir(&path)
            .args(["--headless=new","--disable-background-networking","--disable-breakpad","--disable-component-update",
                "--disable-backgrounding-occluded-windows","--disable-renderer-backgrounding","--disable-default-apps","--disable-extensions","--disable-sync","--no-default-browser-check","--no-first-run",
                "--disable-domain-reliability","--metrics-recording-only","--disable-popup-blocking",
                "--disable-features=MediaRouter,OptimizationHints,AutofillServerCommunication,Translate",
                "--password-store=basic","--use-mock-keychain","--window-size=1280,800"])
            .arg(format!("--user-data-dir={}",path.to_string_lossy()));
        if offline {
            cmd.args([
                "--host-resolver-rules=MAP * ~NOTFOUND",
                "--proxy-server=http://127.0.0.1:0",
                "--proxy-bypass-list=<-loopback>",
            ]);
        }
        let (tx, rx) = mpsc::channel(64);
        let (incoming, mut frames) = mpsc::channel(32);
        let child = transport(cmd, &path, temporary, rx, incoming).await?;
        let dead = CancellationToken::new();
        let browser = Arc::new(Self {
            downloads: tempfile::Builder::new().prefix("t3-downloads-").tempdir()?,
            commands: tx,
            next: AtomicU64::new(1),
            events: broadcast::channel(384).0,
            inflight: Default::default(),
            dead: dead.clone(),
            child: Mutex::new(Some(child)),
        });
        let weak = Arc::downgrade(&browser);
        tokio::spawn(async move {
            while let Some(bytes) = frames.recv().await {
                let Some(browser) = weak.upgrade() else { break };
                let Ok(packet) = serde_json::from_slice::<Value>(&bytes) else {
                    continue;
                };
                if let Some(id) = packet["id"].as_u64() {
                    if let Ok(mut calls) = browser.inflight.lock()
                        && let Some(reply) = calls.remove(&id)
                    {
                        let _ = reply.send(packet);
                    }
                } else if packet["method"].is_string() {
                    let _ = browser.events.send(Arc::new(packet));
                }
            }
            dead.cancel();
        });
        tokio::time::timeout(
            Duration::from_secs(15),
            browser.call("Browser.getVersion", json!({}), None),
        )
        .await
        .context("The preview browser did not start")??;
        Ok(browser)
    }
    pub async fn call(&self, name: &str, params: Value, session: Option<&str>) -> Result<Value> {
        ensure!(!self.dead.is_cancelled(), "Browser stopped");
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let mut msg = json!({"id":id,"method":name,"params":params});
        if let Some(key) = session {
            msg["sessionId"] = json!(key);
        }
        let bytes = serde_json::to_vec(&msg)?;
        ensure!(bytes.len() <= LIMIT, "Browser command too large");
        self.inflight
            .lock()
            .map_err(|_| anyhow::anyhow!("Browser unavailable"))?
            .insert(id, tx);
        let _ticket = Ticket(id, self.inflight.clone());
        let request = async {
            self.commands
                .send(bytes)
                .await
                .map_err(|_| anyhow::anyhow!("Browser disconnected"))?;
            let mut response = rx.await.context("Browser disconnected")?;
            if let Some(err) = response.get("error") {
                bail!(
                    "Browser {name}: {}",
                    err["message"]
                        .as_str()
                        .unwrap_or("Operation failed")
                        .chars()
                        .take(512)
                        .collect::<String>()
                );
            }
            Ok(response["result"].take())
        };
        let result = tokio::select! {
            _=self.dead.cancelled()=>bail!("Browser disconnected"),
            result=tokio::time::timeout(Duration::from_secs(25),request)=>result.context("Browser request timed out")?,
        };
        result.map_err(|e: anyhow::Error| anyhow::anyhow!("{name}: {e}"))
    }
    pub async fn page(self: &Arc<Self>) -> Result<Page> {
        let target = self
            .call(
                "Target.createTarget",
                json!({"url":"about:blank","background":false}),
                None,
            )
            .await?;
        self.attach(crate::required(&target, "targetId")?).await
    }
    pub async fn attach(self: &Arc<Self>, target: &str) -> Result<Page> {
        let attach = self
            .call(
                "Target.attachToTarget",
                json!({"targetId":target,"flatten":true}),
                None,
            )
            .await?;
        let session = crate::required(&attach, "sessionId")?.to_owned();
        let page = Page {
            browser: self.clone(),
            session,
            target: target.to_string(),
        };
        for name in [
            "Page.enable",
            "Runtime.enable",
            "Network.enable",
            "DOM.enable",
        ] {
            page.call(name, json!({})).await?;
        }
        page.call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        )
        .await?;
        Ok(page)
    }
    fn post(&self, name: &str, params: Value) {
        let msg =
            json!({"id":self.next.fetch_add(1,Ordering::Relaxed),"method":name,"params":params});
        let _ = self.commands.try_send(msg.to_string().into_bytes());
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.post("Browser.close", json!({}));
        self.dead.cancel();
        if let Ok(child) = self.child.get_mut()
            && let Some(mut guard) = child.take()
        {
            use wait_timeout::ChildExt;
            // Give Chromium a short window to persist cookies, then reap it.
            let _ = guard.process.wait_timeout(Duration::from_millis(240));
        }
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        self.browser
            .post("Target.closeTarget", json!({"targetId":self.target}));
    }
}
impl Page {
    pub async fn call(&self, name: &str, params: Value) -> Result<Value> {
        self.browser.call(name, params, Some(&self.session)).await
    }
    pub async fn evaluate(&self, expression: &str, wait: bool) -> Result<Value> {
        let mut result = self
            .call(
                "Runtime.evaluate",
                json!({"expression":expression,"awaitPromise":wait,"returnByValue":true,
            "timeout":12000,"userGesture":true}),
            )
            .await?;
        if let Some(error) = result.get("exceptionDetails") {
            let why = error["exception"]["description"]
                .as_str()
                .or(error["text"].as_str())
                .unwrap_or("Page script failed");
            bail!("{}", why.chars().take(1000).collect::<String>())
        }
        Ok(result["result"]["value"].take())
    }
    pub async fn size(&self, width: u64, height: u64, scale: f64) -> Result<()> {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":height,
            "screenWidth":width,"screenHeight":height,"deviceScaleFactor":scale,"mobile":false}),
        )
        .await?;
        Ok(())
    }
    pub async fn appearance(&self, preference: &str) -> Result<()> {
        let features = if preference == "system" {
            json!([])
        } else {
            json!([{"name":"prefers-color-scheme","value":preference}])
        };
        self.call("Emulation.setEmulatedMedia", json!({"features":features}))
            .await?;
        Ok(())
    }
    pub async fn capture(&self, format: &str, options: Value) -> Result<String> {
        let mut args = json!({"format":format,"fromSurface":true,"captureBeyondViewport":false,"optimizeForSpeed":false});
        if let Some(fields) = options.as_object() {
            args.as_object_mut().unwrap().extend(fields.clone());
        }
        let result = self.call("Page.captureScreenshot", args).await?;
        Ok(crate::required(&result, "data")?.to_owned())
    }
}

type Out = mpsc::Receiver<Vec<u8>>;
type In = mpsc::Sender<Vec<u8>>;

#[cfg(unix)]
async fn transport(
    mut cmd: Command,
    _folder: &Path,
    profile: Option<TempDir>,
    mut out: Out,
    incoming: In,
) -> Result<Guard> {
    use command_fds::{CommandFdExt, FdMapping};
    use std::os::unix::net::UnixStream;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream as Socket,
    };
    let (sender, read_end) = UnixStream::pair()?;
    let (reader, write_end) = UnixStream::pair()?;
    sender.set_nonblocking(true)?;
    reader.set_nonblocking(true)?;
    let mut sender = Socket::from_std(sender)?;
    let mut reader = Socket::from_std(reader)?;
    cmd.fd_mappings(vec![
        FdMapping {
            parent_fd: read_end.into(),
            child_fd: 3,
        },
        FdMapping {
            parent_fd: write_end.into(),
            child_fd: 4,
        },
    ])?;
    let process = cmd
        .args(["--remote-debugging-pipe", "about:blank"])
        .spawn()
        .context("Cannot start Chrome")?;
    drop(cmd);
    tokio::spawn(async move {
        while let Some(mut packet) = out.recv().await {
            packet.push(0);
            if sender.write_all(&packet).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut packet = Vec::new();
        let mut buf = vec![0u8; 65536];
        while let Ok(count) = reader.read(&mut buf).await {
            if count == 0 {
                break;
            }
            let mut data = &buf[..count];
            while let Some(pos) = data.iter().position(|v| *v == 0) {
                packet.extend_from_slice(&data[..pos]);
                if incoming.send(std::mem::take(&mut packet)).await.is_err() {
                    return;
                }
                data = &data[pos + 1..];
            }
            packet.extend_from_slice(data);
            if packet.len() > LIMIT {
                break;
            }
        }
    });
    Ok(Guard {
        process,
        _profile: profile,
    })
}

#[cfg(windows)]
async fn transport(
    mut cmd: Command,
    folder: &Path,
    profile: Option<TempDir>,
    mut out: Out,
    incoming: In,
) -> Result<Guard> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{connect_async, tungstenite::Message};
    let marker = folder.join("DevToolsActivePort");
    if marker.try_exists()? {
        fs::remove_file(&marker)?;
    }
    let process = cmd
        .args([
            "--remote-debugging-port=0",
            "--remote-debugging-address=127.0.0.1",
            "about:blank",
        ])
        .spawn()?;
    let guard = Guard {
        process,
        _profile: profile,
    };
    let (mut stream, _) = tokio::time::timeout(Duration::from_secs(12), async {
        let mut clock = tokio::time::interval(Duration::from_millis(80));
        loop {
            clock.tick().await;
            let Ok(contents) = fs::read_to_string(&marker) else {
                continue;
            };
            let mut lines = contents.lines();
            let Some(port) = lines.next().and_then(|s| s.parse::<u16>().ok()) else {
                continue;
            };
            let Some(route) = lines.next().filter(|s| s.starts_with("/devtools/browser/")) else {
                continue;
            };
            return connect_async(format!("ws://127.0.0.1:{port}{route}")).await;
        }
    })
    .await??;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                data=out.recv()=>{
                    let Some(data)=data else{break};
                    if stream.send(Message::Text(String::from_utf8_lossy(&data).to_string().into())).await.is_err(){break;}
                }
                frame=stream.next()=>match frame{
                    Some(Ok(Message::Text(text)))=>if incoming.send(text.as_bytes().to_vec()).await.is_err(){break;},
                    Some(Ok(Message::Ping(_)))=>continue,
                    _=>break,
                }
            }
        }
    });
    Ok(guard)
}

// These fixtures bypass the host's render pool and each start a fresh
// Chromium instance. Keep their cold starts and teardown from overlapping.
#[cfg(test)]
pub(super) static BROWSER_FIXTURE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn isolated_profile_and_private_transport() {
        if executable().is_none() {
            return;
        }
        let _fixture = BROWSER_FIXTURE.lock().await;
        let browser = Browser::launch(None, true).await.unwrap();
        let page = browser.page().await.unwrap();
        page.size(517, 433, 1.).await.unwrap();
        page.appearance("dark").await.unwrap();
        assert_eq!(page.evaluate("[location.href,innerWidth,innerHeight,matchMedia('(prefers-color-scheme: dark)').matches]",false).await.unwrap(),json!(["about:blank",517,433,true]));
        let png = page.capture("png", Value::Null).await.unwrap();
        assert!(png.starts_with("iVBOR"));
        assert_eq!(
            page.evaluate("Promise.resolve(1+3)", true).await.unwrap(),
            4
        );
        assert!(
            page.evaluate("throw new Error('broken')", true)
                .await
                .is_err()
        );
        let other = browser.page().await.unwrap();
        assert_ne!(page.target, other.target);
        assert_eq!(
            other.evaluate("location.href", false).await.unwrap(),
            "about:blank"
        );
    }
}
