use super::*;

pub(super) fn normalize(raw: &str) -> Result<String> {
    let input = raw.trim();
    ensure!(!input.is_empty(), "empty");
    ensure!(
        input.len() <= 2048 && !input.chars().any(char::is_control),
        "parse"
    );
    let head = input.split('/').next().unwrap_or_default();
    let bare = !input.contains("://")
        && (!head.contains(':')
            || head.starts_with('[')
            || head.rsplit_once(':').is_some_and(|(_, port)| {
                port.split(['?', '#'])
                    .next()
                    .is_some_and(|p| p.parse::<u16>().is_ok())
            }));
    let normalized = if bare {
        format!("http://{input}")
    } else {
        input.to_owned()
    };
    let url = Url::parse(&normalized).map_err(|_| anyhow::anyhow!("parse"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "unsupported-protocol"
    );
    ensure!(
        url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.as_str().len() <= 2048,
        "parse"
    );
    Ok(url.to_string())
}

pub(super) fn loading(url: &str) -> Value {
    json!({"_tag":"Loading","url":url,"title":""})
}

pub(super) fn validate(view: &Value) -> Result<()> {
    if view["_tag"] == "fill" {
        return Ok(());
    }
    let (w, h) = size(view, (0, 0));
    ensure!(
        matches!(s(view, "_tag"), "preset" | "freeform")
            && (240..=3840).contains(&w)
            && (240..=3840).contains(&h)
            && w * h <= 3840 * 2160,
        "Invalid viewport"
    );
    Ok(())
}
pub(super) fn size(view: &Value, fill: (u64, u64)) -> (u64, u64) {
    if view["_tag"] == "fill" {
        fill
    } else {
        (
            view["width"].as_u64().unwrap_or_default(),
            view["height"].as_u64().unwrap_or_default(),
        )
    }
}
pub(super) async fn apply(page: &Page, row: &Value, fill: (u64, u64)) -> Result<()> {
    let (w, h) = size(&row["viewport"], fill);
    let zoom = row["zoomFactor"].as_f64().unwrap_or(1.);
    ensure!((0.25..=5.).contains(&zoom), "Invalid zoom");
    page.size(
        (w as f64 / zoom).round().min(6000.) as u64,
        (h as f64 / zoom).round().min(6000.) as u64,
        zoom,
    )
    .await?;
    let scheme = row["colorScheme"].as_str().unwrap_or("system");
    ensure!(
        matches!(scheme, "dark" | "light" | "system"),
        "Invalid color scheme"
    );
    page.appearance(scheme).await
}

pub(super) async fn adjust(host: &Host, tab: &Tab, input: &Value) -> Result<Value> {
    let mut snapshot = tab.snapshot();
    if let Some(view) = input.get("viewport") {
        validate(view)?;
        snapshot["viewport"] = view.clone();
    }
    for key in ["zoomFactor", "colorScheme", "reveal", "revealRequest"] {
        if let Some(value) = input.get(key).filter(|v| !v.is_null()) {
            snapshot[key] = value.clone();
        }
    }
    let request = if input["hardReload"] == true || input["clear"].is_string() {
        let mut request = json!({});
        for key in ["hardReload", "clear"] {
            if let Some(v) = input.get(key) {
                request[key] = v.clone();
            }
        }
        Some(request)
    } else {
        None
    };
    if let Some(page) = &tab.page {
        let fill = lock(&tab.data).fill;
        apply(page, &snapshot, fill).await?;
        if let Some(clear) = input["clear"].as_str() {
            page.call(
                match clear {
                    "cookies" => "Network.clearBrowserCookies",
                    "cache" => "Network.clearBrowserCache",
                    _ => bail!("Unknown storage type"),
                },
                json!({}),
            )
            .await?;
        }
        if flag(input, "hardReload") {
            page.call("Page.reload", json!({"ignoreCache":true}))
                .await?;
        }
    }
    let changed = host.preview.change(tab, "resized", request, |current| {
        for key in [
            "viewport",
            "colorScheme",
            "zoomFactor",
            "reveal",
            "revealRequest",
        ] {
            if let Some(v) = snapshot.get(key) {
                current[key] = v.clone();
            }
        }
    })?;
    if tab.page.is_some() {
        let _ = viewer::refresh(tab).await;
    }
    Ok(changed)
}

pub(super) fn report(host: &Host, tab: &Tab, nav: Value, back: bool, forward: bool) -> Result<()> {
    ensure!(
        matches!(
            s(&nav, "_tag"),
            "Idle" | "Loading" | "Success" | "LoadFailed"
        ),
        "Invalid navigation status"
    );
    let event = if nav["_tag"] == "LoadFailed" {
        "failed"
    } else {
        "navigated"
    };
    host.preview.change(tab, event, None, |row| {
        row["navStatus"] = nav;
        row["canGoBack"] = json!(back);
        row["canGoForward"] = json!(forward);
    })?;
    Ok(())
}

async fn fail(host: &Host, tab: &Tab, url: &str, why: &str) -> Result<()> {
    let nav =
        json!({"_tag":"LoadFailed","url":url,"title":"","code":-1,"description":short(why,450)});
    let v = tab.snapshot();
    report(
        host,
        tab,
        nav,
        flag(&v, "canGoBack"),
        flag(&v, "canGoForward"),
    )
}
pub(super) async fn navigate(host: &Host, tab: &Tab, url: &str) -> Result<()> {
    let page = tab.page()?;
    let url = normalize(url)?;
    let snapshot = tab.snapshot();
    report(
        host,
        tab,
        loading(&url),
        flag(&snapshot, "canGoBack"),
        flag(&snapshot, "canGoForward"),
    )?;
    {
        let mut row = lock(&tab.data);
        row.references.clear();
        row.chooser = Value::Null;
        row.dialog = Value::Null;
    }
    let result = page.call("Page.navigate", json!({"url":url})).await;
    match result {
        Ok(v) if v["errorText"].is_string() => fail(host, tab, &url, s(&v, "errorText")).await?,
        Err(err) => {
            fail(host, tab, &url, &err.to_string()).await?;
            return Err(err);
        }
        _ => {}
    }
    Ok(())
}

pub(super) async fn refresh(host: &Host, tab: &Tab) -> Result<()> {
    let page = tab.page()?;
    let history = page.call("Page.getNavigationHistory", json!({})).await?;
    let entries = rows(&history, "entries");
    let index = history["currentIndex"].as_u64().unwrap_or(0) as usize;
    let entry = entries.get(index).context("No browser history")?;
    let url = s(entry, "url");
    let back = index > 0;
    let forward = index + 1 < entries.len();
    let previous = tab.snapshot();
    if previous["navStatus"]["_tag"] == "LoadFailed" && previous["navStatus"]["url"] == url {
        return Ok(());
    }
    if url == "about:blank" && previous["navStatus"]["_tag"] == "Loading" {
        return Ok(());
    }
    let nav = if url == "about:blank" {
        json!({"_tag":"Idle"})
    } else {
        json!({"_tag":"Success","url":short(url,2048),"title":short(s(entry,"title"),512)})
    };
    report(host, tab, nav, back, forward)
}
pub(super) async fn history(tab: &Tab, forward: bool) -> Result<()> {
    let page = tab.page()?;
    let history = page.call("Page.getNavigationHistory", json!({})).await?;
    let index = history["currentIndex"].as_i64().unwrap_or(0) + if forward { 1 } else { -1 };
    let requested = rows(&history, "entries")
        .get(index as usize)
        .context("No history entry")?;
    page.call(
        "Page.navigateToHistoryEntry",
        json!({"entryId":requested["id"]}),
    )
    .await?;
    Ok(())
}

pub(super) fn remember(log: &mut VecDeque<Value>, value: Value) {
    if log.len() == 100 {
        log.pop_front();
    }
    log.push_back(value);
}
fn diagnostics(row: &mut State, method: &str, params: &Value) {
    match method {
        "Runtime.consoleAPICalled" => {
            let text = rows(params, "args")
                .iter()
                .take(16)
                .map(|arg| match arg.get("value") {
                    Some(Value::String(text)) => short(text, 500),
                    Some(value) => short(&value.to_string(), 500),
                    None => short(s(arg, "description"), 500),
                })
                .collect::<Vec<_>>()
                .join(" ");
            remember(
                &mut row.console,
                json!({"level":params["type"],"text":short(&text,2000),"timestamp":now()}),
            );
        }
        "Runtime.exceptionThrown" => remember(
            &mut row.console,
            json!({"level":"error","timestamp":now(),
            "text":short(s(&params["exceptionDetails"]["exception"],"description"),2000)}),
        ),
        "Network.requestWillBeSent" => {
            if let Ok(mut url) = Url::parse(s(&params["request"], "url"))
                && matches!(url.scheme(), "http" | "https")
            {
                url.set_query(None);
                url.set_fragment(None);
                let _ = url.set_password(None);
                let _ = url.set_username("");
                remember(
                    &mut row.network,
                    json!({"id":params["requestId"],"url":short(url.as_str(),1024),
                "method":params["request"]["method"],"status":null,"failed":false,"timestamp":now()}),
                );
            }
        }
        "Network.responseReceived" | "Network.loadingFailed" => {
            if let Some(entry) = row
                .network
                .iter_mut()
                .rev()
                .find(|r| r["id"] == params["requestId"])
            {
                if method == "Network.loadingFailed" {
                    entry["failed"] = json!(true);
                    entry["errorText"] = params["errorText"].clone();
                } else {
                    entry["status"] = params["response"]["status"].clone();
                }
            }
        }
        _ => {}
    }
}
pub(super) async fn observe(
    host: Weak<Host>,
    tab: Weak<Tab>,
    mut events: broadcast::Receiver<Arc<Value>>,
    closed: CancellationToken,
    dead: CancellationToken,
) {
    loop {
        let event = tokio::select! {
            biased;
            _=closed.cancelled()=>return,
            _=dead.cancelled()=>break,
            frame=events.recv()=>match frame{Ok(v)=>v,Err(broadcast::error::RecvError::Lagged(_))=>continue,Err(_)=>break}
        };
        let (Some(tab), Some(host)) = (tab.upgrade(), host.upgrade()) else {
            return;
        };
        let Ok(page) = tab.page() else { return };
        let params = &event["params"];
        let method = s(&event, "method");
        if method == "Target.detachedFromTarget" && params["sessionId"] == page.session {
            break;
        }
        if method == "Target.targetCreated" && params["targetInfo"]["openerId"] == page.target {
            let name = s(&params["targetInfo"], "targetId");
            if !name.is_empty() && params["targetInfo"]["type"] == "page" {
                let _ = popup::adopt(&host, &tab, name).await;
            }
            continue;
        }
        if method.starts_with("Browser.download") {
            files::download_event(&tab, method, params).await;
            continue;
        }
        if event["sessionId"] != page.session {
            continue;
        }
        match method {
            "Page.screencastFrame" => {
                let _ = viewer::image(&tab, params).await;
            }
            "Page.frameNavigated" if params["frame"]["parentId"].is_null() => {
                let frame = &params["frame"];
                let url = s(frame, "url");
                lock(&tab.data).frame_id = s(frame, "id").into();
                lock(&tab.data).references.clear();
                lock(&tab.data).uploads.clear();
                popup::close(&tab);
                let old = std::mem::take(&mut lock(&tab.data).chooser);
                if old.is_object() {
                    tab.signal(json!({"type":"fileChooserClosed","id":old["id"]}));
                }
                if url.starts_with("http://") || url.starts_with("https://") {
                    let _ = host.preview.change(&tab, "navigated", None, |row| {
                        row["navStatus"] = loading(&short(url, 2048))
                    });
                }
            }
            "Page.loadEventFired" | "Page.navigatedWithinDocument" | "Page.frameStoppedLoading" => {
                if lock(&tab.data).dialog.is_null() {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), refresh(&host, &tab)).await;
                }
            }
            "Page.javascriptDialogOpening" => {
                lock(&tab.data).dialog = json!({"dialogId":id(),"type":params["type"],"message":short(s(params,"message"),2000),
                    "defaultValue":short(s(params,"defaultPrompt"),1000)});
                tab.signal(json!({"type":"control"}));
            }
            "Page.javascriptDialogClosed" => {
                lock(&tab.data).dialog = Value::Null;
                tab.signal(json!({"type":"control"}));
            }
            "Page.fileChooserOpened" => {
                let accept = files::accepted(page, params).await;
                let chooser = json!({"type":"fileChooser","id":id(),"multiple":params["mode"]=="selectMultiple","accept":accept,"node":params["backendNodeId"]});
                lock(&tab.data).chooser = chooser.clone();
                tab.signal(chooser);
            }
            "Inspector.targetCrashed" => break,
            _ => diagnostics(&mut lock(&tab.data), method, params),
        }
    }
    if let (Some(host), Some(tab)) = (host.upgrade(), tab.upgrade()) {
        let _ = host.preview.close(&tab.thread, Some(&tab.key));
    }
}
