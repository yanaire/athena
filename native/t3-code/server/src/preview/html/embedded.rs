//! Private surfaces never enter the preview tab list. Only a persisted
//! MCP app item can receive a bridge and only its original provider can
//! service requests. Losing the sandbox document revokes the bridge.
use super::*;
use tokio::sync::{mpsc, oneshot};

struct ContextData {
    host: Shared,
    thread: String,
    item: Value,
    theme: Value,
    world: u64,
}
impl ContextData {
    async fn post(&self, tab: &Tab, data: Value) -> Result<()> {
        let expression = format!("window.t3Post({data})");
        ensure!(
            expression.len() <= 4 * 1024 * 1024,
            "App response too large"
        );
        tab.page()?
            .call(
                "Runtime.evaluate",
                json!({"contextId":self.world,"expression":expression}),
            )
            .await?;
        Ok(())
    }
    async fn app(&self, operation: &'static str, mut params: Value) -> Result<Value> {
        ensure!(params.is_object(), "Invalid app request");
        params["threadId"] = json!(self.thread);
        params["itemId"] = self.item["id"].clone();
        params["conversationThreadId"] = json!(self.thread);
        let host = self.host.clone();
        tokio::task::spawn_blocking(move || host.app_api(operation, &params)).await?
    }
    async fn confirm(tab: &Tab, kind: &str, text: &str, payload: Value) -> Result<()> {
        let key = id();
        let (tx, rx) = oneshot::channel();
        lock(&tab.data).consent = Some((key.clone(), tx));
        tab.signal(
            json!({"type":"appRequest","key":key,"kind":kind,"text":text,"payload":payload}),
        );
        let result = tokio::time::timeout(Duration::from_secs(90), rx).await;
        tab.signal(json!({"type":"appRequestClosed","key":key}));
        lock(&tab.data).consent = None;
        ensure!(matches!(result, Ok(Ok(true))), "Declined");
        Ok(())
    }
    fn initialize(&self, tab: &Tab) -> Value {
        let (width, height) = lock(&tab.data).fill;
        let theme = if self.theme["appearance"] == "light" {
            "light"
        } else {
            "dark"
        };
        json!({"protocolVersion":"2026-01-26","hostInfo":{"name":"t3-code","version":env!("CARGO_PKG_VERSION")},
            "hostCapabilities":{"openLinks":{},"serverTools":{},"serverResources":{},"logging":{},
                "message":{"text":{}},"updateModelContext":{"text":{},"structuredContent":{}},"sandbox":{},"downloadFile":{}},
            "hostContext":{"theme":theme,"displayMode":"inline","availableDisplayModes":["inline"],"platform":"desktop",
                "containerDimensions":{"width":width,"maxHeight":height.max(1024)},"styles":{"variables":self.theme["colors"]}}})
    }
    async fn handle(&self, tab: &Tab, method: &str, params: Value) -> Result<Value> {
        match method {
            "ui/initialize" => return Ok(self.initialize(tab)),
            "ping" => {}
            "resources/read" => return self.app("mcpApps.readResource", params).await,
            "tools/call" => {
                let name = required(&params, "name")?;
                let info = self.app("mcpApps.toolInfo", json!({"name":name})).await?;
                ensure!(info["callable"] == true, "Tool is not callable");
                if info["readOnly"] != true {
                    let action =
                        format!("{}/{}", s(&self.item["output"]["t3McpApp"], "server"), name);
                    Self::confirm(tab, "tool", &action, params["arguments"].clone()).await?;
                }
                let mut args = params;
                if args["arguments"].is_null() {
                    args["arguments"] = json!({});
                }
                return self.app("mcpApps.callTool", args).await;
            }
            "ui/update-model-context" => {
                self.app("mcpApps.updateModelContext", params).await?;
            }
            "ui/open-link" => {
                let link = required(&params, "url")?;
                ensure!(
                    link.starts_with("https://") || link.starts_with("http://"),
                    "Invalid external link"
                );
                Self::confirm(tab, "link", &navigation::normalize(link)?, Value::Null).await?;
            }
            "ui/message" => {
                ensure!(params["role"] == "user", "Unsupported role");
                let blocks = params["content"]
                    .as_array()
                    .map_or_else(|| std::slice::from_ref(&params["content"]), Vec::as_slice);
                ensure!(
                    blocks.iter().all(|block| block["type"] == "text"),
                    "Only text messages are supported"
                );
                let text = blocks
                    .iter()
                    .map(|v| s(v, "text"))
                    .collect::<Vec<_>>()
                    .join("\n");
                ensure!(
                    !text.trim().is_empty() && text.len() <= 20000,
                    "Expected a short message"
                );
                Self::confirm(tab, "message", &text, Value::Null).await?;
            }
            "ui/download-file" => {
                let requests = rows(&params, "contents");
                ensure!(
                    !requests.is_empty() && requests.len() <= 8,
                    "Invalid downloads"
                );
                for file in requests {
                    let mut payload = file["resource"].clone();
                    if file["type"] == "resource_link" {
                        let uri = required(file, "uri")?;
                        let response = self.app("mcpApps.readResource", json!({"uri":uri})).await?;
                        payload = rows(&response, "contents")
                            .iter()
                            .find(|r| r["uri"] == uri)
                            .context("Missing resource")?
                            .clone();
                    }
                    let name = file["name"]
                        .as_str()
                        .or_else(|| s(&payload, "uri").rsplit('/').next())
                        .unwrap_or("file");
                    let name = short(&name.replace(['\\', '/', ':', '\r', '\n'], "_"), 150);
                    ensure!(
                        (payload["blob"].is_string() || payload["text"].is_string())
                            && payload.to_string().len() < 8 * 1024 * 1024,
                        "Unsupported download"
                    );
                    Self::confirm(tab, "download", &name, payload).await?;
                }
            }
            "ui/request-display-mode" => return Ok(json!({"mode":"inline"})),
            _ => bail!("Unknown app method"),
        }
        Ok(json!({}))
    }
    async fn serve(self, tab: Weak<Tab>, mut rx: mpsc::Receiver<Value>) {
        let mut initialized = false;
        let mut sent = false;
        while let Some(request) = rx.recv().await {
            let Some(tab) = tab.upgrade() else {
                break;
            };
            let method = s(&request, "method");
            if method == "ui/notifications/initialized" && initialized && !sent {
                sent = true;
                let calls = [
                    (
                        "ui/notifications/tool-input",
                        json!({"arguments":self.item["input"]}),
                    ),
                    (
                        "ui/notifications/tool-result",
                        self.item["output"]["result"].clone(),
                    ),
                ];
                for (event, value) in calls {
                    if value.is_object() {
                        let _ = self
                            .post(&tab, json!({"jsonrpc":"2.0","method":event,"params":value}))
                            .await;
                    }
                }
                continue;
            }
            if method == "ui/notifications/size-changed" && initialized {
                if let Some(h) = request["params"]["height"]
                    .as_f64()
                    .filter(|v| v.is_finite() && *v > 0.)
                {
                    tab.signal(json!({"type":"pageHeight","height":h.ceil().clamp(80.,2000.)}));
                }
                continue;
            }
            if method == "ui/notifications/request-teardown" {
                tab.closed.cancel();
                break;
            }
            let req = &request["id"];
            if !req.is_number() && !req.is_string() {
                continue;
            }
            if method == "ui/initialize" {
                initialized = true;
            }
            let mut reply = json!({"jsonrpc":"2.0","id":req});
            if initialized {
                match self.handle(&tab, method, request["params"].clone()).await {
                    Ok(v) => reply["result"] = v,
                    Err(e) => {
                        reply["error"] = json!({"code":-32000,"message":short(&e.to_string(),500)})
                    }
                }
            } else {
                reply["error"] = json!({"code":-32002,"message":"Initialize the app first"});
            }
            if self.post(&tab, reply).await.is_err() {
                break;
            }
        }
    }
}

async fn observe(
    tab: Weak<Tab>,
    mut events: broadcast::Receiver<Arc<Value>>,
    bridge: Option<ContextData>,
    main_frame: String,
) {
    let (tx, rx) = mpsc::channel(16);
    let mut app = tokio::task::JoinSet::new();
    let world = bridge.as_ref().map(|ctx| ctx.world);
    if let Some(ctx) = bridge {
        app.spawn(ctx.serve(tab.clone(), rx));
    }
    let mut sandbox = None;
    while let Ok(event) = events.recv().await {
        let Some(tab) = tab.upgrade() else {
            break;
        };
        let Ok(page) = tab.page() else {
            break;
        };
        if event["sessionId"] != page.session {
            continue;
        }
        let params = &event["params"];
        match s(&event, "method") {
            "Page.screencastFrame" => {
                let _ = viewer::image(&tab, params).await;
            }
            "Runtime.bindingCalled"
                if params["name"] == "t3Bridge"
                    && world.is_some()
                    && params["executionContextId"].as_u64() == world =>
            {
                let payload = s(params, "payload");
                if payload.len() <= 512 * 1024
                    && let Ok(msg) = serde_json::from_str::<Value>(payload)
                    && msg["jsonrpc"] == "2.0"
                {
                    let _ = tx.try_send(msg);
                }
            }
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                if frame["id"] == main_frame || sandbox.as_deref() == frame["id"].as_str() {
                    break;
                }
                if frame["parentId"] == main_frame && frame["url"] == "about:srcdoc" {
                    sandbox = frame["id"].as_str().map(str::to_owned);
                }
            }
            "Page.frameDetached"
                if sandbox.is_some() && params["frameId"].as_str() == sandbox.as_deref() =>
            {
                break;
            }
            "Inspector.targetCrashed" => break,
            _ => {}
        }
    }
    if let Some(tab) = tab.upgrade() {
        tab.closed.cancel();
    }
}

impl crate::Workspace {
    pub async fn inline_view(
        &self,
        thread: &str,
        item_id: &str,
        width: u64,
        height: u64,
        theme: Value,
    ) -> Result<BrowserView> {
        let host = &self.0;
        let item = host.database.read(|db| {
            let p = Projection::load(db, thread)?;
            Ok(p.row("turnItems", item_id)?.clone())
        })?;
        ensure!(
            item["type"] == "dynamic_tool" && item["status"] == "completed",
            "The app is unavailable"
        );
        let app = &item["output"]["t3McpApp"];
        let embedded = app["attachmentId"].is_string();
        let source = if embedded {
            app
        } else {
            &item["output"]["structuredContent"]["htmlRender"]
        };
        let key = required(source, "attachmentId")?;
        let (path, metadata) = host.attachment(key)?;
        ensure!(
            if embedded {
                metadata["mimeType"] == "text/html;profile=mcp-app"
            } else {
                metadata["rendered"] == true
            },
            "Unexpected attachment"
        );
        ensure!(
            !path.is_symlink() && path.metadata()?.len() <= source::PAGE_LIMIT as u64 + 32 * 1024,
            "Invalid document"
        );
        let data = tokio::fs::read_to_string(path).await?;
        let markup = if embedded {
            frame::document(&data, &theme)
        } else {
            let css = frame::variables(&theme);
            let scheme = if theme["appearance"] == "light" {
                "light"
            } else {
                "dark"
            };
            data.replacen(
                "</style>",
                &format!(":root{{{css}color-scheme:{scheme}}}</style>"),
                1,
            )
        };
        let width = width.clamp(160, 2200);
        let height = height.clamp(80, 2000);
        let page = frame::page(width, height, &theme).await?;
        // Only the isolated parent world has the binding. A nested frame
        // cannot call Rust directly or send a request as the parent.
        let tree = page.call("Page.getFrameTree", json!({})).await?;
        let main_frame = required(&tree["frameTree"]["frame"], "id")?.to_owned();
        let world = if embedded {
            let data = page
                .call(
                    "Page.createIsolatedWorld",
                    json!({"frameId":main_frame,"worldName":id()}),
                )
                .await?;
            let world = data["executionContextId"]
                .as_u64()
                .context("App host not initialized")?;
            page.call(
                "Runtime.addBinding",
                json!({"name":"t3Bridge","executionContextId":world}),
            )
            .await?;
            Some(world)
        } else {
            None
        };
        let events = page.browser.events.subscribe();
        frame::load(&page, &markup, world).await?;
        let bridge = world.map(|world| ContextData {
            host: host.clone(),
            thread: thread.into(),
            item,
            theme,
            world,
        });
        let snapshot = json!({"viewport":{"_tag":"fill"},"colorScheme":if markup.contains("color-scheme:light"){"light"}else{"dark"}});
        let tab = Arc::new(Tab {
            key: id(),
            thread: thread.into(),
            profile: String::new(),
            page: Some(page),
            closed: CancellationToken::new(),
            data: Mutex::new(State {
                snapshot,
                inline: true,
                fill: (width, height),
                ..Default::default()
            }),
            frames: Default::default(),
            mutate: AsyncMutex::new(()),
            notifications: broadcast::channel(64).0,
        });
        let view = viewer::embedded(host.clone(), tab.clone())?;
        let weak = Arc::downgrade(&tab);
        tokio::spawn(observe(weak, events, bridge, main_frame));
        Ok(view)
    }
}

impl crate::Workspace {
    pub fn report_inline_theme(&self, thread: &str, theme: Value) {
        let mut themes = lock(&self.0.preview.themes);
        themes.retain(|_, row| row.0 != "native");
        themes.insert(thread.to_owned(), ("native".to_owned(), theme));
    }
}
