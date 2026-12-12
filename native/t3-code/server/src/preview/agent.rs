//! Turn-scoped control of server-owned preview tabs. Human viewers may
//! always take control, including while a locator is waiting or recording.
use super::*;
use crate::worker::Turn;
pub(super) mod actions;
mod recording;
mod snapshot;

#[derive(Default)]
pub(super) struct Session {
    current: Weak<Tab>,
    ended: CancellationToken,
    captures: HashMap<String, recording::Capture>,
}
pub(crate) struct Scope {
    host: Shared,
    run: String,
    thread: String,
}
impl Scope {
    pub(crate) fn new(turn: &Turn) -> Self {
        lock(&turn.host.preview.agents).insert(turn.run.clone(), Session::default());
        Self {
            host: turn.host.clone(),
            run: turn.run.clone(),
            thread: turn.thread.clone(),
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        let registry = &self.host.preview;
        if let Some(session) = lock(&registry.agents).remove(&self.run) {
            session.ended.cancel();
        }
        for tab in registry.for_thread(&self.thread) {
            tab.release(&format!("agent:{}", self.run));
        }
    }
}
pub(crate) fn enabled(settings: &Value, thread: &Value) -> bool {
    let key = s(thread, "projectId");
    !crate::mcp::remote::fenced(thread)
        && settings["projectSettingsOverrides"][key]["enableAgentBrowserAccess"]
            .as_bool()
            .or(settings["projectAgentBrowserAccessOverrides"][key].as_bool())
            .unwrap_or(settings["enableAgentBrowserAccess"] != false)
}
fn owner_name(owner: Option<&str>) -> &'static str {
    match owner {
        None => "unclaimed",
        Some(v) if v.starts_with("agent:") => "agent",
        _ => "human",
    }
}
fn status(turn: &Turn, tab: Option<&Tab>, owner: &str) -> Result<Value> {
    let host = &turn.host;
    let cfg = profiles(host)?;
    let profiles = rows(&cfg, "profiles")
        .iter()
        .map(|p| json!({"id":p["id"],"name":p["name"],"incognito":p["kind"]=="incognito"}))
        .collect::<Vec<_>>();
    let tabs=host.preview.for_thread(&turn.thread).into_iter().filter(|t|t.page.is_some()).map(|t|{
        let r=lock(&t.data);
        let mut v=json!({"tabId":t.key,"profileId":t.profile,"url":r.snapshot["navStatus"]["url"],"visible":!r.viewers.is_empty(),
            "owner":owner_name(r.owner.as_deref()),"ownedByCaller":r.owner.as_deref()==Some(owner)});
        if let Some(id)=r.snapshot.get("openerTabId"){v["openerTabId"]=id.clone();}
        v
    }).collect::<Vec<_>>();
    let mut out = json!({"available":executable().is_some(),"visible":false,"tabId":null,"url":null,
        "title":null,"loading":false,"profiles":profiles,"defaultProfileId":cfg["defaultProfileId"],"tabs":tabs});
    if let Some(tab) = tab {
        let r = lock(&tab.data);
        let nav = &r.snapshot["navStatus"];
        out["tabId"] = json!(tab.key);
        out["visible"] = json!(!r.viewers.is_empty());
        out["downloads"] = json!(
            r.downloads
                .iter()
                .filter(|v| v["agent"] == true)
                .collect::<Vec<_>>()
        );
        if r.viewers.is_empty() {
            out["notVisibleReason"] = json!("Open this thread's browser panel to view this tab.");
        }
        out["url"] = nav["url"].clone();
        out["title"] = nav["title"].clone();
        out["loading"] = json!(nav["_tag"] == "Loading");
        if nav["_tag"] == "LoadFailed" {
            out["loadError"] = nav.clone();
        }
        out["control"] = json!({"owner":owner_name(r.owner.as_deref()),"ownedByCaller":r.owner.as_deref()==Some(owner),"generation":r.generation});
        out["dialog"] = r.dialog.clone();
        if r.chooser.is_object() {
            out["fileChooser"] =
                json!({"multiple":r.chooser["multiple"],"accept":r.chooser["accept"]});
        }
        out["viewportSetting"] = r.snapshot["viewport"].clone();
        let (w, h) = navigation::size(&out["viewportSetting"], r.fill);
        out["viewport"] = json!({"width":w,"height":h});
    }
    Ok(out)
}
fn url(input: &Value) -> Result<Option<String>> {
    let target = &input["target"];
    let dest = match s(target, "kind") {
        "environment-port" => {
            let port = target["port"]
                .as_u64()
                .filter(|v| (1..=65535).contains(v))
                .context("Invalid dev server port")?;
            let scheme = target["protocol"].as_str().unwrap_or("http");
            let path = s(target, "path").trim_start_matches('/');
            ensure!(matches!(scheme, "http" | "https"), "Invalid protocol");
            format!("{scheme}://127.0.0.1:{port}/{path}")
        }
        "url" => required(target, "url")?.to_string(),
        _ if target.is_null() => match input["url"].as_str() {
            Some(raw) => raw.to_string(),
            None => return Ok(None),
        },
        _ => bail!("Invalid target"),
    };
    navigation::normalize(&dest).map(Some)
}
pub const PRESETS: &[(&str, &str, u64, u64)] = &[
    ("iphone-se", "iPhone SE", 375, 667),
    ("iphone-xr", "iPhone XR", 414, 896),
    ("iphone-12-pro", "iPhone 12 Pro", 390, 844),
    ("iphone-14-pro-max", "iPhone 14 Pro Max", 430, 932),
    ("pixel-7", "Pixel 7", 412, 915),
    ("samsung-galaxy-s8-plus", "Samsung Galaxy S8+", 360, 740),
    (
        "samsung-galaxy-s20-ultra",
        "Samsung Galaxy S20 Ultra",
        412,
        915,
    ),
    ("ipad-mini", "iPad Mini", 768, 1024),
    ("ipad-air", "iPad Air", 820, 1180),
    ("ipad-pro", "iPad Pro", 1024, 1366),
    ("surface-pro-7", "Surface Pro 7", 912, 1368),
    ("surface-duo", "Surface Duo", 540, 720),
    ("galaxy-z-fold-5", "Galaxy Z Fold 5", 344, 882),
    ("asus-zenbook-fold", "Asus Zenbook Fold", 853, 1280),
    ("samsung-galaxy-a51-71", "Samsung Galaxy A51/71", 412, 914),
    ("nest-hub", "Nest Hub", 1024, 600),
    ("nest-hub-max", "Nest Hub Max", 1280, 800),
];
fn setting(input: &Value) -> Result<Value> {
    let dimensions = input["width"].is_number() || input["height"].is_number();
    let preset = input["preset"].is_string();
    let orientation = s(input, "orientation");
    let view = match s(input, "mode") {
        "fill" if !dimensions && !preset && orientation.is_empty() => json!({"_tag":"fill"}),
        "freeform" if !preset && orientation.is_empty() => {
            json!({"_tag":"freeform","width":input["width"],"height":input["height"]})
        }
        "preset" if !dimensions => {
            let &(id, _, mut w, mut h) = PRESETS
                .iter()
                .find(|r| r.0 == s(input, "preset"))
                .context("Unknown preset")?;
            if (orientation == "landscape" && w < h) || (orientation == "portrait" && w > h) {
                std::mem::swap(&mut w, &mut h);
            }
            json!({"_tag":"preset","width":w,"height":h,"presetId":id})
        }
        _ => bail!("Invalid preview dimensions"),
    };
    navigation::validate(&view)?;
    Ok(view)
}
fn current(turn: &Turn, input: &Value, owner: &str) -> Result<Option<Arc<Tab>>> {
    let registry = &turn.host.preview;
    if let Some(key) = input["tabId"].as_str() {
        let tab = registry.lookup(&turn.thread, key)?;
        tab.page()?;
        return Ok(Some(tab));
    }
    let recent = lock(&registry.agents)
        .get(&turn.run)
        .context("Turn ended")?
        .current
        .upgrade();
    if let Some(tab) = recent.filter(|t| !t.closed.is_cancelled()) {
        return Ok(Some(tab));
    }
    let tabs = registry.for_thread(&turn.thread);
    let best = tabs
        .iter()
        .rev()
        .filter(|t| t.page.is_some())
        .min_by_key(|t| {
            let row = lock(&t.data);
            if row.owner.as_deref() == Some(owner) {
                0
            } else if row.owner.is_none() {
                1
            } else {
                2
            }
        });
    Ok(best.cloned())
}

async fn navigate(host: &Host, tab: &Tab, input: &Value, target: &str) -> Result<()> {
    navigation::navigate(host, tab, target).await?;
    if input["readiness"] == "none" {
        return Ok(());
    }
    loop {
        if tab.snapshot()["navStatus"]["_tag"] == "LoadFailed" || lock(&tab.data).dialog.is_object()
        {
            return Ok(());
        }
        if let Ok(state) = tab.page()?.evaluate("document.readyState", false).await
            && (state == "complete"
                || state == "interactive" && input["readiness"] == "domContentLoaded")
        {
            if state == "complete" {
                navigation::refresh(host, tab).await?;
            }
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}
fn artifacts(host: &Host) -> Result<PathBuf> {
    let folder = host.state.join("browser-artifacts");
    std::fs::create_dir_all(&folder)?;
    ensure!(
        !folder.is_symlink() && folder.is_dir(),
        "Invalid preview storage"
    );
    Ok(folder)
}
fn reveal(input: &Value) -> bool {
    input["open"]
        .as_bool()
        .or(input["show"].as_bool())
        .unwrap_or(true)
}

pub(crate) async fn invoke(turn: &Turn, name: &str, input: &Value, full: bool) -> Result<Value> {
    let owner = format!("agent:{}", turn.run);
    let registry = &turn.host.preview;
    let mut tab = current(turn, input, &owner)?;
    if name == "preview_status" {
        return status(turn, tab.as_deref(), &owner);
    }
    let mut target = None;
    let mut created = false;
    if name == "preview_open" {
        target = url(input)?;
        let cfg = profiles(&turn.host)?;
        let specified = input["profileId"].as_str();
        if let Some(id) = specified {
            ensure!(
                rows(&cfg, "profiles").iter().any(|p| p["id"] == id),
                "Unknown browser profile"
            );
        }
        let fresh = input["reuseExistingTab"] == false;
        if input["tabId"].is_string() {
            ensure!(
                !fresh
                    && tab
                        .as_ref()
                        .is_some_and(|t| specified.is_none_or(|id| t.profile == id)),
                "Tab and profile do not match"
            );
        } else if fresh
            || tab.as_ref().is_some_and(|t| {
                specified.is_some_and(|id| id != t.profile)
                    || lock(&t.data)
                        .owner
                        .as_deref()
                        .is_some_and(|who| who != owner)
            })
        {
            tab = None;
        }
        if tab.is_none() {
            tab=Some(open(&turn.host,&json!({"threadId":turn.thread,"profileId":specified,"runtime":"server","reveal":reveal(input)}),None).await?);
            created = true;
        }
    }
    let tab = tab.context("Open a preview tab first")?;
    let read_only = matches!(name, "preview_wait_for" | "preview_snapshot");
    let (ended, lost) = {
        let mut sessions = lock(&registry.agents);
        let session = sessions.get_mut(&turn.run).context("Turn ended")?;
        if !read_only || lock(&tab.data).owner.is_none() {
            tab.claim(&owner, false)?;
        }
        session.current = Arc::downgrade(&tab);
        (session.ended.clone(), lock(&tab.data).control_lost.clone())
    };
    let operation = async {
        if name == "preview_dialog" {
            let mut msg = input.clone();
            msg["type"] = json!("dialog");
            input::viewer(&turn.host, &tab, &owner, &msg).await?;
            return status(turn, Some(&tab), &owner);
        }
        let _guard = tab.mutate.lock().await;
        ensure!(read_only || tab.owns(&owner), "Control changed");
        let page = tab.page()?;
        if name != "preview_recording_stop" && lock(&tab.data).dialog.is_object() {
            bail!("Handle the pending dialog first");
        }
        match name {
            "preview_open" | "preview_navigate" => {
                if name == "preview_navigate" {
                    ensure!(
                        input["url"].is_string() != input["target"].is_object(),
                        "Provide one navigation target"
                    );
                    target = Some(url(input)?.context("Missing destination")?);
                } else if !created && reveal(input) {
                    registry.change(&tab, "resized", None, |v| {
                        v["revealRequest"] = json!({"id":id(),"force":true})
                    })?;
                }
                page.call("Page.bringToFront", json!({})).await?;
                if let Some(dest) = target {
                    navigate(&turn.host, &tab, input, &dest).await?;
                }
                status(turn, Some(&tab), &owner)
            }
            "preview_resize" => {
                let setting = setting(input)?;
                navigation::adjust(&turn.host, &tab, &json!({"viewport":setting})).await?;
                let viewport = status(turn, Some(&tab), &owner)?["viewport"].take();
                Ok(json!({"tabId":tab.key,"setting":setting,"viewport":viewport}))
            }
            "preview_set_appearance" => {
                navigation::adjust(&turn.host, &tab, input).await?;
                Ok(json!({"tabId":tab.key,"colorScheme":input["colorScheme"]}))
            }
            "preview_snapshot" => snapshot::capture(turn, &tab, input).await,
            "preview_act" => actions::act(turn, &tab, input, full).await,
            "preview_evaluate" => Ok(
                json!({"value":page.evaluate(required(input,"expression")?,flag(input,"awaitPromise")).await?}),
            ),
            "preview_wait_for" => actions::wait(&tab, input).await,
            "preview_recording_start" => recording::start(turn, &tab).await,
            "preview_recording_stop" => recording::stop(turn, &tab).await,
            _ => bail!("Unknown preview request"),
        }
    };
    let millis = if name == "preview_recording_stop" {
        120_000
    } else {
        input["timeoutMs"]
            .as_u64()
            .unwrap_or(15000)
            .clamp(50, 60000)
    };
    let mut action = Action::start(&tab, name, input);
    let result = tokio::select! {
        biased;
        _=ended.cancelled()=>Err(anyhow::anyhow!("Turn ended")),
        _=tab.closed.cancelled()=>Err(anyhow::anyhow!("Preview closed")),
        _=lost.cancelled()=>Err(anyhow::anyhow!("Control transferred to the viewer")),
        v=tokio::time::timeout(Duration::from_millis(millis),operation)=>v.unwrap_or_else(|_|Err(anyhow::anyhow!("Preview operation timed out"))),
    };
    action.finish(if result.is_ok() {
        "succeeded"
    } else {
        "failed"
    });
    result
}

struct Action<'a> {
    tab: &'a Tab,
    key: String,
}
impl<'a> Action<'a> {
    fn start(tab: &'a Tab, name: &str, input: &Value) -> Self {
        let key = id();
        let name = if name == "preview_act" {
            s(input, "action")
        } else {
            name.trim_start_matches("preview_")
        };
        navigation::remember(
            &mut lock(&tab.data).actions,
            json!({"id":key,"action":name,"status":"running","startedAt":now()}),
        );
        Self { tab, key }
    }
    fn finish(&mut self, status: &str) {
        if !self.key.is_empty()
            && let Some(entry) = lock(&self.tab.data)
                .actions
                .iter_mut()
                .find(|row| row["id"] == self.key)
        {
            entry["status"] = json!(status);
            entry["completedAt"] = json!(now());
        }
        self.key.clear();
    }
}
impl Drop for Action<'_> {
    fn drop(&mut self) {
        self.finish("interrupted");
    }
}
