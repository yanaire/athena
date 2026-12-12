//! The device panel has its own enable switch. It does not grant a
//! provider permission to control a simulator or start a paid device.
use crate::{Host, Shared, auth, db::Projection, flag, id, now, process, required, rpc::Stream};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio_util::sync::CancellationToken;
mod actions;
mod agent;
mod cloud;
mod machine;
mod tools;
mod transport;
pub(crate) use agent::{available, execute, invoke};
pub use agent::{run, selected};
pub(crate) use cloud::{protect, service};
pub(crate) use transport::routes;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn rows<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
fn host_id(v: &Value) -> &str {
    v["hostId"].as_str().unwrap_or("local")
}
fn local() -> Value {
    json!({"id":"local","kind":"local","label":"This machine"})
}
fn configs(settings: &Value) -> Vec<Value> {
    let mut all = vec![local()];
    for (key, kind) in [
        ("deviceHosts", "ssh"),
        ("easDeviceHosts", "eas"),
        ("simlockDeviceHosts", "simlock"),
    ] {
        if kind == "simlock" && settings["simlockDeviceHostsEnabled"] != true {
            continue;
        }
        for value in rows(settings, key) {
            let mut v = value.clone();
            v["kind"] = json!(kind);
            all.push(v);
        }
    }
    all
}
fn configured(settings: &Value, key: &str) -> Result<Value> {
    ensure!(
        settings["enableDeviceSupport"] == true,
        "Device support is disabled"
    );
    configs(settings)
        .into_iter()
        .find(|row| row["id"] == key)
        .context("Host is unavailable")
}
fn is_remote(config: &Value) -> bool {
    matches!(s(config, "kind"), "eas" | "simlock")
}

#[derive(Default)]
struct Cache {
    revision: u64,
    hosts: Vec<Value>,
    statuses: BTreeMap<String, Value>,
    devices: Vec<Value>,
    sessions: Vec<Value>,
    booting: Vec<Value>,
    details: HashMap<(String, String), Value>,
}
pub(crate) struct Devices {
    cache: Mutex<Cache>,
    updates: watch::Sender<u64>,
    refresh: AsyncMutex<()>,
    gates: Mutex<HashMap<String, std::sync::Weak<AsyncMutex<()>>>>,
    pub(super) leases: cloud::Leases,
    hubs: tools::Hubs,
    launchers: agent::Launchers,
}
impl Default for Devices {
    fn default() -> Self {
        Self {
            cache: Default::default(),
            updates: watch::channel(0).0,
            refresh: Default::default(),
            gates: Default::default(),
            leases: Default::default(),
            launchers: Default::default(),
            hubs: Default::default(),
        }
    }
}
impl Devices {
    pub(crate) fn reconfigure(&self, old: &Value, settings: &Value) {
        let disabled =
            old["enableDeviceSupport"] == true && settings["enableDeviceSupport"] != true;
        let changes = [
            "enableDeviceSupport",
            "enableAgentDeviceAccess",
            "deviceOnboardingCompleted",
            "deviceHosts",
            "easDeviceHosts",
            "simlockDeviceHosts",
            "simlockDeviceHostsEnabled",
        ];
        let permissions = old["enableAgentDeviceAccess"] != settings["enableAgentDeviceAccess"]
            || old["projectSettingsOverrides"] != settings["projectSettingsOverrides"];
        if !permissions && !changes.iter().any(|k| old[*k] != settings[*k]) {
            return;
        }
        let old_entries = configs(old);
        let new_entries = configs(settings);
        let keep = |key: &str| {
            !disabled
                && old_entries
                    .iter()
                    .any(|v| v["id"] == key && new_entries.contains(v))
        };
        if permissions || disabled {
            self.launchers.retain(&[]);
        }
        if disabled {
            self.hubs.stop();
        }
        self.update(|cache| {
            cache.hosts.retain(|v| keep(s(v, "id")));
            cache.statuses.retain(|key, _| keep(key));
            cache.devices.retain(|v| keep(host_id(v)));
            cache.sessions.retain(|v| keep(host_id(v)));
            cache.booting.retain(|v| keep(host_id(v)));
            cache.details.retain(|(key, _), _| keep(key));
        });
    }
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.updates.subscribe()
    }
    fn update(&self, op: impl FnOnce(&mut Cache)) {
        let mut cache = lock(&self.cache);
        op(&mut cache);
        self.launchers.retain(&cache.sessions);
        cache.revision += 1;
        self.updates.send_replace(cache.revision);
    }
    fn gate(&self, host: &str) -> Arc<AsyncMutex<()>> {
        let mut gates = lock(&self.gates);
        gates.retain(|_, v| v.strong_count() > 0);
        if let Some(gate) = gates.get(host).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(AsyncMutex::new(()));
        gates.insert(host.to_string(), Arc::downgrade(&gate));
        gate
    }
    fn state(&self, settings: &Value) -> Value {
        let enabled = flag(settings, "enableDeviceSupport");
        let cache = lock(&self.cache);
        let mut hosts = Vec::new();
        let mut eas = Vec::new();
        let mut simlock = Vec::new();
        let mut statuses = BTreeMap::new();
        for cfg in configs(settings) {
            let id = s(&cfg, "id").to_owned();
            let summary = cache
                .hosts
                .iter()
                .find(|item| item["id"] == id)
                .cloned()
                .unwrap_or_else(|| summary(&cfg, false, false));
            let target = match s(&cfg, "kind") {
                "eas" => &mut eas,
                "simlock" => &mut simlock,
                _ => &mut hosts,
            };
            target.push(summary);
            let status = if !enabled {
                json!({"status":"disabled"})
            } else {
                cache
                    .statuses
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| json!({"status":"idle"}))
            };
            statuses.insert(id, status);
        }
        let mut out = json!({"supportsHostRetry":true,"supportsToolInspection":true,"supportsToolUpdate":true,"supportsEasHosts":true,"supportsSimlockHosts":true,
            "hosts":hosts,"easHosts":eas,"simlockHosts":simlock,"hostStatus":statuses["local"]["status"],"hostStatuses":statuses,
            "devices":[],"sessions":[],"bootingDevices":[],"revision":cache.revision,"agentAccessEnabled":flag(settings,"enableAgentDeviceAccess"),
            "hubBasePath":"/api/device-hub","onboardingCompleted":flag(settings,"deviceOnboardingCompleted")});
        if let Some(detail) = statuses["local"].get("detail") {
            out["hostStatusDetail"] = detail.clone();
        }
        if enabled {
            for (key, values) in [
                ("devices", &cache.devices),
                ("sessions", &cache.sessions),
                ("bootingDevices", &cache.booting),
            ] {
                out[key] = json!(
                    values
                        .iter()
                        .filter(|v| statuses.contains_key(host_id(v)))
                        .collect::<Vec<_>>()
                );
            }
        }
        out
    }
    fn device(&self, host: &str, key: &str) -> Option<Value> {
        let cache = lock(&self.cache);
        let mut found = cache.devices.iter().filter(|d| {
            host_id(d) == host
                && (d["id"] == key
                    || (d["platform"] == "android"
                        && d["physical"] == false
                        && d["booted"] == true
                        && d["name"] == key))
        });
        let one = found.next()?;
        (found.next().is_none()).then(|| one.clone())
    }
}

fn summary(cfg: &Value, ios: bool, android: bool) -> Value {
    let mut v = json!({"kind":cfg["kind"],"id":cfg["id"],"label":cfg["label"],"platforms":[],
        "hubInstalled":false,"agentDeviceInstalled":false});
    for (platform, available) in [("ios", ios), ("android", android)] {
        let mut item = json!({"platform":platform,"available":available});
        if !available {
            item["reason"] = json!(if platform == "ios" {
                "iOS simulator tools unavailable"
            } else {
                "Android SDK unavailable"
            });
        }
        v["platforms"].as_array_mut().unwrap().push(item);
    }
    v
}
struct Scan {
    summary: Value,
    devices: Vec<Value>,
    status: Value,
}
async fn scan(host: &Shared, cfg: Value, inspect: bool) -> Result<Scan> {
    if is_remote(&cfg) {
        cloud::scan(host, &cfg, inspect).await
    } else {
        let machine = machine::Machine::new(host, &cfg)?;
        tokio::task::spawn_blocking(move || machine.scan(inspect)).await?
    }
}
async fn refresh(host: &Shared, settings: &Value, input: &Value) -> Result<Value> {
    let service = &host.devices;
    let _guard = service.refresh.lock().await;
    let inspect = flag(input, "inspectOnly") || settings["enableDeviceSupport"] != true;
    if !inspect && let Some(tool) = input["updateTool"].as_str() {
        service.update(|c| {
            c.statuses
                .insert("local".into(), json!({"status":"installing"}));
        });
        if let Err(e) = tools::update(host, tool).await {
            service.update(|c| {
                c.statuses.insert(
                    "local".into(),
                    json!({"status":"failed","detail":e.to_string()}),
                );
            });
            return Err(e);
        }
    }
    if settings["enableDeviceSupport"] != true && !flag(input, "inspectOnly") {
        return Ok(service.state(settings));
    }
    let only = input["retryHostId"].as_str();
    let hosts = configs(settings)
        .into_iter()
        .filter(|cfg| only.is_none_or(|h| cfg["id"] == h))
        .collect::<Vec<_>>();
    ensure!(!hosts.is_empty(), "Host is unavailable");
    service.update(|cache| {
        for cfg in &hosts {
            let key = s(cfg, "id");
            if !cache.statuses.contains_key(key) || only.is_some() {
                cache
                    .statuses
                    .insert(key.into(), json!({"status":"starting"}));
            }
        }
    });
    let scans = futures_util::future::join_all(hosts.into_iter().map(|cfg| async move {
        let task = scan(host, cfg.clone(), inspect);
        let scan = tokio::time::timeout(Duration::from_secs(40), task)
            .await
            .unwrap_or_else(|_| Err(anyhow!("Device discovery timed out")));
        (cfg, scan)
    }))
    .await;
    let current = host.database.settings()?;
    let current_hosts = configs(&current);
    service.update(|c| {
        for (cfg, result) in scans {
            if !current_hosts.contains(&cfg) || (!inspect && current["enableDeviceSupport"] != true)
            {
                continue;
            }
            let key = s(&cfg, "id");
            let row = match result {
                Ok(v) => v,
                Err(e) => Scan {
                    summary: summary(&cfg, false, false),
                    devices: vec![],
                    status: json!({"status":"failed","detail":e.to_string()}),
                },
            };
            c.hosts.retain(|h| h["id"] != key);
            c.hosts.push(row.summary);
            if !inspect {
                c.devices.retain(|d| host_id(d) != key);
                c.devices.extend(row.devices);
                c.statuses.insert(key.into(), row.status);
            } else {
                c.statuses.entry(key.into()).and_modify(|s| {
                    if s["status"] == "starting" {
                        *s = json!({"status":"idle"});
                    }
                });
            }
        }
    });
    Ok(service.state(&current))
}

fn thread(host: &Host, input: &Value) -> Result<String> {
    let thread = required(input, "threadId")?;
    host.database.read(|db| {
        Projection::load(db, thread)?;
        Ok(())
    })?;
    Ok(thread.into())
}
async fn identify(host: &Shared, settings: &Value, input: &Value) -> Result<(Value, Value)> {
    let (key, device) = (host_id(input), required(input, "deviceId")?);
    let cfg = configured(settings, key)?;
    if host.devices.device(key, device).is_none() {
        refresh(host, settings, &json!({"retryHostId":key})).await?;
    }
    ensure!(
        configured(&host.database.settings()?, key)? == cfg,
        "Device configuration changed"
    );
    let found = host
        .devices
        .device(key, device)
        .context("Device not found")?;
    ensure!(
        input["platform"]
            .as_str()
            .is_none_or(|p| found["platform"] == p),
        "Device not found"
    );
    Ok((cfg, found))
}
struct Boot<'a>(&'a Devices, String, String);
impl Drop for Boot<'_> {
    fn drop(&mut self) {
        self.0.update(|cache| {
            cache
                .booting
                .retain(|r| r["hostId"] != self.1 || r["id"] != self.2)
        });
    }
}
async fn open(host: &Shared, settings: &Value, input: &Value) -> Result<Value> {
    let thread = thread(host, input)?;
    let service = &host.devices;
    let key = host_id(input);
    let gate = service.gate(key);
    let _guard = gate.lock().await;
    let (cfg, mut device) = identify(host, settings, input).await?;
    if device["booted"] != true {
        ensure!(input["boot"] != false, "Device is not booted");
        ensure!(
            is_remote(&cfg) || !flag(&device, "physical"),
            "Physical device is offline"
        );
        let _boot = Boot(service, key.into(), s(&device, "id").into());
        service.update(|cache| {
            let mut boot = device.clone();
            boot["threadId"] = json!(thread);
            cache.booting.push(boot);
        });
        if is_remote(&cfg) {
            device = cloud::start(host, &cfg, &device, &thread).await?;
        } else {
            let machine = machine::Machine::new(host, &cfg)?;
            device = tokio::task::spawn_blocking(move || machine.boot(device)).await??;
        }
        service.update(|c| {
            c.devices.retain(|d| {
                host_id(d) != key
                    || ((is_remote(&cfg) || d["id"] != input["deviceId"])
                        && d["id"] != device["id"])
            });
            c.devices.push(device.clone());
        });
    }
    let live = host.database.settings()?;
    ensure!(
        configured(&live, key)? == cfg,
        "Device configuration changed"
    );
    if let Some(existing) = lock(&service.cache)
        .sessions
        .iter()
        .find(|v| v["threadId"] == thread && host_id(v) == key && v["deviceId"] == device["id"])
        .cloned()
    {
        return Ok(existing);
    }
    let session = json!({"threadId":thread,"hostId":key,"deviceId":device["id"],"platform":device["platform"],"openedAt":now()});
    service.update(|c| {
        c.sessions.retain(|v| {
            v["threadId"] != thread || host_id(v) != key || v["deviceId"] != device["id"]
        });
        c.sessions.push(session.clone());
    });
    host.database.put("devices.last", &thread, &session)?;
    Ok(session)
}
async fn shutdown(host: &Shared, settings: &Value, input: &Value) -> Result<()> {
    let key = host_id(input);
    let gate = host.devices.gate(key);
    let _guard = gate.lock().await;
    shutdown_locked(host, settings, input).await
}
async fn shutdown_locked(host: &Shared, settings: &Value, input: &Value) -> Result<()> {
    let key = host_id(input);
    let (cfg, device) = identify(host, settings, input).await?;
    ensure!(
        is_remote(&cfg) || !flag(&device, "physical"),
        "A physical device cannot be shut down"
    );
    if device["booted"] == true {
        if is_remote(&cfg) {
            cloud::stop(host, &cfg, &device).await?;
        } else {
            let machine = machine::Machine::new(host, &cfg)?;
            let d = device.clone();
            tokio::task::spawn_blocking(move || machine.shutdown(&d)).await??;
        }
    }
    host.devices.update(|c| {
        c.sessions
            .retain(|v| host_id(v) != key || v["deviceId"] != device["id"]);
        c.details.remove(&(key.into(), s(&device, "id").into()));
        if let Some(row) = c
            .devices
            .iter_mut()
            .find(|v| host_id(v) == key && v["id"] == device["id"])
        {
            row["booted"] = json!(false);
            if row["platform"] == "android" && !is_remote(&cfg) {
                row["id"] = row["name"].clone();
            }
        }
    });
    Ok(())
}
async fn close(host: &Shared, settings: &Value, input: &Value) -> Result<()> {
    let thread = thread(host, input)?;
    let matches = |row: &Value| {
        row["threadId"] == thread
            && input["hostId"].as_str().is_none_or(|id| host_id(row) == id)
            && input["deviceId"]
                .as_str()
                .is_none_or(|id| row["deviceId"] == id)
    };
    let selected = lock(&host.devices.cache)
        .sessions
        .iter()
        .filter(|v| matches(v))
        .cloned()
        .collect::<Vec<_>>();
    for row in selected {
        let gate = host.devices.gate(host_id(&row));
        let _guard = gate.lock().await;
        if !lock(&host.devices.cache).sessions.contains(&row) {
            continue;
        }
        let shared = lock(&host.devices.cache).sessions.iter().any(|v| {
            v["hostId"] == row["hostId"]
                && v["deviceId"] == row["deviceId"]
                && v["threadId"] != thread
        });
        ensure!(
            !flag(input, "shutdown") || !shared,
            "Other threads are using this device"
        );
        if flag(input, "shutdown")
            || !shared && configured(settings, host_id(&row)).is_ok_and(|cfg| is_remote(&cfg))
        {
            shutdown_locked(host, settings, &row).await?;
        }
        host.devices.update(|c| c.sessions.retain(|v| *v != row));
    }
    Ok(())
}
async fn configure(host: &Shared, previous: &Value, input: &Value) -> Result<Value> {
    let mut patch = json!({});
    for (k, setting) in [
        ("enabled", "enableDeviceSupport"),
        ("agentAccessEnabled", "enableAgentDeviceAccess"),
        ("onboardingCompleted", "deviceOnboardingCompleted"),
    ] {
        if let Some(v) = input[k].as_bool() {
            patch[setting] = json!(v);
        }
    }
    if input["enabled"] == false {
        cloud::stop_all(host, previous).await?;
        host.devices.hubs.stop();
    }
    let settings = host.database.update_settings(host, &patch, None)?;
    Ok(host.devices.state(&settings))
}
fn active_session(host: &Host, input: &Value) -> bool {
    lock(&host.devices.cache).sessions.iter().any(|v| {
        v["threadId"] == input["threadId"]
            && v["deviceId"] == input["deviceId"]
            && host_id(v) == host_id(input)
    })
}
pub(crate) async fn frame(host: &Shared, input: &Value) -> Result<Vec<u8>> {
    let settings = host.database.settings()?;
    let active = || active_session(host, input);
    ensure!(active(), "Device session closed");
    let (_, bytes) = agent::capture(host, &settings, input).await?;
    ensure!(active(), "Device session closed");
    Ok(bytes)
}
pub(crate) async fn request(
    host: &Shared,
    method: &str,
    input: &Value,
    stream: Option<&Stream>,
) -> Result<Value> {
    let settings = host.database.settings()?;
    match method {
        "subscribeDeviceState" => {
            let mut changes = host.devices.updates.subscribe();
            let mut config = host.database.config_changes.subscribe();
            let sink = stream.context("Subscription required")?;
            let mut previous = Value::Null;
            loop {
                changes.borrow_and_update();
                config.borrow_and_update();
                let state = host.devices.state(&host.database.settings()?);
                if state != previous {
                    sink.one(state.clone()).await?;
                    previous = state;
                }
                tokio::select! {res=changes.changed()=>res?,res=config.changed()=>res?}
            }
        }
        "device.configure" => configure(host, &settings, input).await,
        "device.testHost" => {
            let mut config = input.clone();
            if config["kind"].is_null() {
                config["kind"] = json!("ssh");
            }
            cloud::validate(&config)?;
            Ok(scan(host, config, false).await?.summary)
        }
        "device.easAccount" | "device.simlockIdentity" => {
            cloud::identity(host, &settings, method, input).await
        }
        "device.list" => refresh(host, &settings, input).await,
        "device.open" => open(host, &settings, input).await,
        "device.close" => {
            close(host, &settings, input).await?;
            Ok(Value::Null)
        }
        "device.shutdown" => {
            shutdown(host, &settings, input).await?;
            Ok(Value::Null)
        }
        "device.detail" | "device.action" => {
            actions::perform(host, &settings, input, method == "device.action").await
        }
        "desktop.device.screenshot" => agent::screenshot(host, &settings, input).await,
        "desktop.device.input" => transport::interact(host, &settings, input).await,
        "desktop.device.state" => Ok(host.devices.state(&settings)),
        _ => bail!("Unknown device operation"),
    }
}

pub(crate) fn failure(method: &str, input: &Value, error: &anyhow::Error) -> Value {
    let message = error.to_string();
    let key = host_id(input);
    let device = s(input, "deviceId");
    if method == "device.easAccount" || method == "device.simlockIdentity" {
        return json!({"_tag":if method=="device.easAccount"{"DeviceEasAccountError"}else{"DeviceSimlockIdentityError"},"reason":message});
    }
    match message.as_str() {
        "Device not found" => json!({"_tag":"DeviceNotFoundError","hostId":key,"deviceId":device}),
        "Device support is disabled" | "Host is unavailable" => {
            json!({"_tag":"DeviceHostUnavailableError","hostId":key,"reason":message})
        }
        "ios:Action unsupported"
        | "android:Action unsupported"
        | "ios:Helper missing"
        | "android:Helper missing" => {
            json!({"_tag":"DeviceActionUnavailableError","operation":s(input,"type"),"platform":if message.starts_with("ios"){"ios"}else{"android"},"reason":if message.ends_with("Action unsupported"){"unsupported"}else{"helper_missing"}})
        }
        _ if method == "device.open" && !device.is_empty() => {
            json!({"_tag":"DeviceBootError","deviceId":device,"hostId":key,
            "reason":if message.contains("timed out"){"timeout"}else{"launch_failed"},"diagnostics":message,"cause":message})
        }
        _ => {
            json!({"_tag":"DeviceOperationError","operation":method,"reason":"request_failed","cause":message})
        }
    }
}
