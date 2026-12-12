//! Browser tabs have one authority for state, metadata and control across
//! desktop, websocket viewers and a running provider turn.
use crate::{Host, Shared, auth, db::Projection, flag, id, now, required, rpc::Stream};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;
use url::Url;
pub(crate) mod agent;
mod cdp;
mod files;
pub(crate) mod html;
mod input;
mod navigation;
mod popup;
mod ports;
mod tunnel;
mod viewer;
pub(crate) use cdp::executable;
use cdp::{Browser, Page};
pub(crate) use viewer::routes;
pub use viewer::{BrowserEvent, BrowserView};
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn rows<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn short(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}
fn lock<T>(v: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    v.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Catalog {
    revision: u64,
    tabs: Vec<Arc<Tab>>,
}
pub(crate) struct Preview {
    epoch: String,
    index: Mutex<Catalog>,
    ports: Arc<tokio::sync::Semaphore>,
    tunnels: Mutex<CancellationToken>,
    renders: tokio::sync::Semaphore,
    agents: Mutex<HashMap<String, agent::Session>>,
    changes: broadcast::Sender<Value>,
    instances: AsyncMutex<HashMap<String, Weak<Browser>>>,
    themes: Mutex<HashMap<String, (String, Value)>>,
}
impl Default for Preview {
    fn default() -> Self {
        Self {
            ports: Arc::new(tokio::sync::Semaphore::new(128)),
            tunnels: Default::default(),
            renders: tokio::sync::Semaphore::new(2),
            agents: Default::default(),
            epoch: id(),
            index: Default::default(),
            changes: broadcast::channel(128).0,
            instances: Default::default(),
            themes: Default::default(),
        }
    }
}
#[derive(Default)]
struct State {
    snapshot: Value,
    owner: Option<String>,
    generation: u64,
    dialog: Value,
    chooser: Value,
    menu: Value,
    fill: (u64, u64),
    console: VecDeque<Value>,
    network: VecDeque<Value>,
    actions: VecDeque<Value>,
    references: HashMap<String, u64>,
    reference_counter: u64,
    frame_id: String,
    viewers: HashMap<String, Option<String>>,
    downloads: VecDeque<Value>,
    pending_downloads: HashMap<String, Value>,
    control_lost: CancellationToken,
    uploads: Vec<tempfile::TempDir>,
    consent: Option<(String, tokio::sync::oneshot::Sender<bool>)>,
    inline: bool,
}
struct Tab {
    key: String,
    thread: String,
    profile: String,
    page: Option<Page>,
    closed: CancellationToken,
    frames: viewer::Frames,
    data: Mutex<State>,
    mutate: AsyncMutex<()>,
    notifications: broadcast::Sender<Value>,
}
impl Tab {
    fn snapshot(&self) -> Value {
        lock(&self.data).snapshot.clone()
    }
    fn page(&self) -> Result<&Page> {
        self.page
            .as_ref()
            .context("The desktop client owns this tab")
    }
    fn signal(&self, message: Value) {
        let _ = self.notifications.send(message);
    }
    fn claim(&self, owner: &str, force: bool) -> Result<u64> {
        let mut row = lock(&self.data);
        if row.owner.as_deref() != Some(owner) {
            ensure!(
                force || row.owner.is_none(),
                "Preview is controlled by another viewer"
            );
            row.control_lost.cancel();
            row.control_lost = CancellationToken::new();
            row.owner = Some(owner.into());
            row.generation += 1;
            row.references.clear();
            self.signal(json!({"type":"control"}));
        }
        Ok(row.generation)
    }
    fn release(&self, owner: &str) {
        let mut row = lock(&self.data);
        if row.owner.as_deref() == Some(owner) {
            row.control_lost.cancel();
            row.control_lost = CancellationToken::new();
            row.owner = None;
            row.generation += 1;
            row.references.clear();
            self.signal(json!({"type":"control"}));
        }
    }
    fn owns(&self, owner: &str) -> bool {
        lock(&self.data).owner.as_deref() == Some(owner)
    }
    fn control(&self, owner: &str, can_operate: bool) -> Value {
        let row = lock(&self.data);
        let controller = match row.owner.as_deref() {
            None => "unclaimed",
            Some(id) if id == owner => "you",
            Some(id) if id.starts_with("agent:") => "agent",
            _ => "another-viewer",
        };
        json!({"type":"control","controller":controller,"generation":row.generation,"dialog":row.dialog,"canOperate":can_operate})
    }
}

fn profiles(host: &Host) -> Result<Value> {
    Ok(host.database.record("browser","profiles")?.unwrap_or_else(||json!({"profiles":[
        {"id":"default","kind":"persistent","name":"Default"},{"id":"private","kind":"incognito","name":"Private"}
    ],"defaultProfileId":"default","recordingFrameRate":30})))
}
fn profile_path(host: &Host, profile: &str) -> PathBuf {
    host.state.join("browser").join(crate::digest(profile))
}

impl Preview {
    fn for_thread(&self, thread: &str) -> Vec<Arc<Tab>> {
        lock(&self.index)
            .tabs
            .iter()
            .filter(|t| t.thread == thread)
            .cloned()
            .collect()
    }
    fn lookup(&self, thread: &str, key: &str) -> Result<Arc<Tab>> {
        lock(&self.index)
            .tabs
            .iter()
            .find(|t| t.thread == thread && t.key == key)
            .cloned()
            .context("Unknown preview session")
    }
    fn list(&self, thread: &str) -> Value {
        let index = lock(&self.index);
        let sessions = index
            .tabs
            .iter()
            .filter(|t| t.thread == thread)
            .map(|tab| tab.snapshot())
            .collect::<Vec<_>>();
        json!({"sessions":sessions,"serverEpoch":self.epoch,"revision":index.revision})
    }
    fn publish(&self, index: &mut Catalog, tab: &Tab, kind: &str, request: Option<Value>) {
        index.revision += 1;
        let mut event = json!({"type":kind,"serverEpoch":self.epoch,"revision":index.revision,"createdAt":now(),"tabId":tab.key,"threadId":tab.thread});
        if kind == "failed" {
            let nav = &tab.snapshot()["navStatus"];
            for field in ["url", "code", "description", "download", "title"] {
                if let Some(v) = nav.get(field) {
                    event[field] = v.clone();
                }
            }
        } else if kind != "closed" {
            event["snapshot"] = tab.snapshot();
        }
        if let Some(value) = request {
            event["request"] = value;
        }
        let _ = self.changes.send(event);
    }
    fn change(
        &self,
        tab: &Tab,
        kind: &str,
        request: Option<Value>,
        edit: impl FnOnce(&mut Value),
    ) -> Result<Value> {
        let mut index = lock(&self.index);
        ensure!(
            index.tabs.iter().any(|t| t.key == tab.key),
            "Unknown preview session"
        );
        let mut row = lock(&tab.data);
        let before = row.snapshot.clone();
        edit(&mut row.snapshot);
        if before == row.snapshot && request.is_none() {
            return Ok(before);
        }
        row.snapshot["updatedAt"] = json!(now());
        let snapshot = row.snapshot.clone();
        drop(row);
        self.publish(&mut index, tab, kind, request);
        Ok(snapshot)
    }
    fn close(&self, thread: &str, key: Option<&str>) -> Result<()> {
        let mut index = lock(&self.index);
        let mut dropped = Vec::new();
        index.tabs.retain(|t| {
            if t.thread == thread && key.is_none_or(|k| k == t.key) {
                dropped.push(t.clone());
                false
            } else {
                true
            }
        });
        for tab in &dropped {
            tab.closed.cancel();
            self.publish(&mut index, tab, "closed", None);
        }
        drop(index);
        Ok(())
    }
}

async fn open(host: &Shared, input: &Value, owner: Option<&str>) -> Result<Arc<Tab>> {
    let thread = required(input, "threadId")?;
    host.database.read(|db| {
        Projection::load(db, thread)?;
        Ok(())
    })?;
    let nav = if let Some(raw) = input["url"].as_str() {
        navigation::loading(&navigation::normalize(raw)?)
    } else {
        json!({"_tag":"Idle"})
    };
    let runtime = input["runtime"].as_str().unwrap_or("server");
    ensure!(
        matches!(runtime, "server" | "desktop"),
        "Unknown preview runtime"
    );
    let view = input
        .get("viewport")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({"_tag":"fill"}));
    navigation::validate(&view)?;
    let cfg = profiles(host)?;
    let profile = input["profileId"]
        .as_str()
        .unwrap_or(s(&cfg, "defaultProfileId"));
    let persistent = rows(&cfg, "profiles")
        .iter()
        .find(|p| p["id"] == profile)
        .is_some_and(|p| p["kind"] == "persistent");
    let registry = &host.preview;
    let mut pool = registry.instances.lock().await;
    {
        let index = lock(&registry.index);
        ensure!(
            index.tabs.len() < 48 && index.tabs.iter().filter(|v| v.thread == thread).count() < 16,
            "Close an existing preview tab first"
        );
    }
    let key = format!("{}_{}", id(), registry.epoch);
    let mut snapshot = json!({"threadId":thread,"tabId":key,"runtime":runtime,"headless":runtime=="server","profileId":profile,
        "viewport":view,"navStatus":nav,"canGoBack":false,"canGoForward":false,"updatedAt":now()});
    for key in ["colorScheme", "zoomFactor", "reveal", "openerTabId"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null()) {
            snapshot[key] = v.clone();
        }
    }
    if let Some(owner) = owner {
        snapshot["automationOwner"] = json!(owner);
    }
    let page = if runtime == "server" {
        pool.retain(|_, v| v.strong_count() > 0);
        let browser = if let Some(browser) = pool
            .get(profile)
            .and_then(Weak::upgrade)
            .filter(|b| !b.dead.is_cancelled())
        {
            browser
        } else {
            ensure!(pool.len() < 8, "Too many active browser profiles");
            let path = profile_path(host, profile);
            ensure!(
                !host.state.join("browser").is_symlink(),
                "Unexpected browser directory"
            );
            let browser = Browser::launch(persistent.then_some(path.as_path()), false).await?;
            browser.call("Browser.setDownloadBehavior",json!({"behavior":"allowAndName","downloadPath":browser.downloads.path(),"eventsEnabled":true}),None).await?;
            browser
                .call(
                    "Target.setDiscoverTargets",
                    json!({"discover":true,"filter":[{"type":"page"}]}),
                    None,
                )
                .await?;
            pool.insert(profile.into(), Arc::downgrade(&browser));
            browser
        };
        let page = browser.page().await?;
        navigation::apply(&page, &snapshot, (1280, 800)).await?;
        Some(page)
    } else {
        None
    };
    let tab = Arc::new(Tab {
        frames: Default::default(),
        key,
        thread: thread.into(),
        profile: profile.into(),
        page,
        closed: CancellationToken::new(),
        data: Mutex::new(State {
            snapshot,
            owner: owner.map(String::from),
            fill: (1280, 800),
            ..Default::default()
        }),
        mutate: AsyncMutex::new(()),
        notifications: broadcast::channel(64).0,
    });
    {
        let mut index = lock(&registry.index);
        index.tabs.push(tab.clone());
        registry.publish(&mut index, &tab, "opened", None);
    }
    drop(pool);
    if let Some(page) = &tab.page {
        tokio::spawn(navigation::observe(
            Arc::downgrade(host),
            Arc::downgrade(&tab),
            page.browser.events.subscribe(),
            tab.closed.clone(),
            page.browser.dead.clone(),
        ));
        if let Some(url) = nav["url"].as_str() {
            let initial = url.to_string();
            let weak = Arc::downgrade(host);
            let holder = tab.clone();
            tokio::spawn(async move {
                if let Some(host) = weak.upgrade() {
                    let _guard = holder.mutate.lock().await;
                    if !holder.closed.is_cancelled() && holder.snapshot()["navStatus"] == nav {
                        let _ = navigation::navigate(&host, &holder, &initial).await;
                    }
                }
            });
        }
    }
    Ok(tab)
}

pub(crate) async fn request(
    host: &Shared,
    method: &str,
    input: &Value,
    stream: Option<&Stream>,
) -> Result<Value> {
    let registry = &host.preview;
    match method {
        "subscribePreviewEvents" => {
            let mut rx = registry.changes.subscribe();
            let stream = stream.context("Not a subscription")?;
            loop {
                stream.one(rx.recv().await?).await?;
            }
        }
        "preview.reportProfiles" => {
            let profiles = rows(input, "profiles");
            ensure!(
                profiles.len() <= 24
                    && profiles
                        .iter()
                        .any(|row| row["id"] == input["defaultProfileId"]),
                "Unknown default profile"
            );
            let mut seen = std::collections::HashSet::new();
            for row in profiles {
                let id = required(row, "id")?;
                ensure!(
                    id.len() <= 256
                        && !id.chars().any(char::is_control)
                        && seen.insert(id)
                        && matches!(s(row, "kind"), "persistent" | "incognito")
                        && required(row, "name")?.chars().count() <= 48,
                    "Invalid browser profile"
                );
            }
            host.database.put("browser", "profiles", input)?;
            return Ok(Value::Null);
        }
        "preview.clearProfile" => {
            let key = required(input, "profileId")?;
            let mut instances = registry.instances.lock().await;
            ensure!(
                !lock(&registry.index).tabs.iter().any(|t| t.profile == key),
                "Close the profile's tabs first"
            );
            instances.remove(key);
            let folder = profile_path(host, key);
            ensure!(
                !host.state.join("browser").is_symlink() && !folder.is_symlink(),
                "Invalid browser directory"
            );
            if folder.try_exists()? {
                tokio::fs::remove_dir_all(folder).await?;
            }
            return Ok(Value::Null);
        }
        "desktop.browser.profiles" => return profiles(host),
        "desktop.browser.servers"
        | "preview.stopLocalServer"
        | "subscribeDiscoveredLocalServers" => {
            return ports::request(host, method, input, stream).await;
        }
        _ => {}
    }
    let thread = required(input, "threadId")?;
    let key = || required(input, "tabId");
    match method {
        "preview.list" => Ok(registry.list(thread)),
        "preview.open" => Ok(open(host, input, None).await?.snapshot()),
        "preview.close" => {
            registry.close(thread, input["tabId"].as_str())?;
            Ok(Value::Null)
        }
        "preview.adjust" | "preview.resize" => {
            let tab = registry.lookup(thread, key()?)?;
            let _guard = tab.mutate.lock().await;
            ensure!(
                tab.page.is_none() || lock(&tab.data).owner.is_none(),
                "Take control of the preview first"
            );
            navigation::adjust(host, &tab, input).await
        }
        "preview.reportStatus" => {
            let tab = registry.lookup(thread, key()?)?;
            ensure!(tab.page.is_none(), "Server tabs report their own status");
            navigation::report(
                host,
                &tab,
                input["navStatus"].clone(),
                flag(input, "canGoBack"),
                flag(input, "canGoForward"),
            )?;
            Ok(Value::Null)
        }
        "subscribeHtmlPreviewTheme" => {
            let stream = stream.context("Not a subscription")?;
            let token = id();
            lock(&registry.themes)
                .insert(thread.to_owned(), (token.clone(), input["theme"].clone()));
            struct Theme<'a>(&'a Preview, &'a str, String);
            impl Drop for Theme<'_> {
                fn drop(&mut self) {
                    let mut themes = lock(&self.0.themes);
                    if themes
                        .get(self.1)
                        .is_some_and(|(token, _)| token == &self.2)
                    {
                        themes.remove(self.1);
                    }
                }
            }
            let _lease = Theme(registry, thread, token);
            stream.one(json!(true)).await?;
            std::future::pending().await
        }
        _ => viewer::desktop(host, method, input).await,
    }
}

pub(crate) fn failure(method: &str, input: &Value, error: &anyhow::Error) -> Value {
    let message = error.to_string();
    let tab = s(input, "tabId");
    match method {
        "preview.clearProfile" => {
            json!({"_tag":"PreviewClearProfileError","profileId":s(input,"profileId"),"cause":message})
        }
        "preview.stopLocalServer" => {
            json!({"_tag":"PreviewStopLocalServerError","reason":match message.as_str(){
            "not-found"|"shared-group"|"unsupported"=>&message,_=>"signal-failed"}})
        }
        _ if message == "Unknown preview session" => {
            json!({"_tag":"PreviewSessionLookupError","threadId":s(input,"threadId"),"tabId":tab})
        }
        _ if method == "preview.open" => {
            json!({"_tag":"PreviewInvalidUrlError","inputLength":s(input,"url").len(),
            "reason":match message.as_str(){"empty"|"parse"|"unsupported-protocol"=>&message,_=>"unexpected"},"cause":message})
        }
        _ => json!({"_tag":"PreviewControlRequiredError","tabId":tab}),
    }
}
