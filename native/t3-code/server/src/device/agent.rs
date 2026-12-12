use super::*;
use crate::worker::Turn;
use base64::{Engine, engine::general_purpose::STANDARD};
use machine::Machine;
mod launcher;
pub(crate) use launcher::{Launchers, execute};
pub use launcher::{run, selected};

pub(crate) fn available(settings: &Value, thread: &Value) -> bool {
    let project = s(thread, "projectId");
    settings["enableDeviceSupport"] == true
        && !crate::mcp::remote::fenced(thread)
        && settings["projectSettingsOverrides"][project]["enableAgentDeviceAccess"]
            .as_bool()
            .unwrap_or(flag(settings, "enableAgentDeviceAccess"))
}
pub(super) async fn capture(
    host: &Shared,
    settings: &Value,
    input: &Value,
) -> Result<(Value, Vec<u8>)> {
    let (cfg, device) = identify(host, settings, input).await?;
    ensure!(device["booted"] == true, "Device is not running");
    let bytes = if is_remote(&cfg) {
        cloud::screenshot(host, &device).await?
    } else {
        let machine = Machine::new(host, &cfg)?;
        let d = device.clone();
        tokio::task::spawn_blocking(move || machine.screenshot(&d)).await??
    };
    ensure!(
        bytes.len() >= 24
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            && bytes.get(12..16) == Some(b"IHDR"),
        "Invalid PNG screenshot"
    );
    let (w, h) =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png)
            .into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w as u64 * h as u64 <= 32_000_000,
        "Invalid screenshot size"
    );
    ensure!(
        configured(&host.database.settings()?, host_id(input))? == cfg,
        "Device configuration changed"
    );
    Ok((device, bytes))
}
pub(super) async fn screenshot(host: &Shared, settings: &Value, input: &Value) -> Result<Value> {
    let (device, bytes) = capture(host, settings, input).await?;
    let number = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
    Ok(
        json!({"device":device,"screenshot":{"mimeType":"image/png","data":STANDARD.encode(&bytes),"width":number(16),"height":number(20)}}),
    )
}
fn resolve(settings: &Value, name: &str) -> Result<String> {
    let all = configs(settings);
    if let Some(entry) = all.iter().find(|v| v["id"] == name) {
        return Ok(s(entry, "id").to_owned());
    }
    let mut found = all
        .iter()
        .filter(|v| s(v, "label").eq_ignore_ascii_case(name));
    let entry = found.next().context("Unknown host. Call device_list")?;
    ensure!(
        found.next().is_none(),
        "Ambiguous host label. Supply hostId"
    );
    Ok(s(entry, "id").to_owned())
}
fn locate(state: &Value, thread: &str, key: Option<&str>, device: Option<&str>) -> Result<Value> {
    let mut sessions = rows(state, "sessions").iter().rev().filter(|row| {
        row["threadId"] == thread
            && key.is_none_or(|id| host_id(row) == id)
            && device.is_none_or(|id| row["deviceId"] == id)
    });
    let opened = sessions
        .next()
        .context("Call device_open in this thread first")?;
    ensure!(
        device.is_none() || sessions.next().is_none(),
        "Provide the hostId for this device"
    );
    Ok(opened.clone())
}
fn target(state: &Value, key: Option<&str>, input: &Value) -> Result<Value> {
    let id = input["deviceId"].as_str();
    let candidates = rows(state, "devices")
        .iter()
        .filter(|v| {
            key.is_none_or(|k| host_id(v) == k)
                && input["platform"]
                    .as_str()
                    .is_none_or(|p| v["platform"] == p)
                && id.is_none_or(|key| v["id"] == key)
        })
        .collect::<Vec<_>>();
    let first = candidates
        .first()
        .context("No matching devices. Call device_list")?;
    ensure!(
        candidates.iter().all(|v| host_id(v) == host_id(first)),
        "Choose a host with hostId"
    );
    ensure!(
        candidates
            .iter()
            .all(|v| v["platform"] == first["platform"]),
        "Choose ios or android with platform"
    );
    Ok((*candidates
        .iter()
        .copied()
        .find(|v| flag(v, "booted"))
        .unwrap_or(first))
    .clone())
}
pub(crate) async fn invoke(turn: &Turn, name: &str, input: &Value) -> Result<Value> {
    let host = &turn.host;
    let thread = &turn.thread;
    let settings = host.database.settings()?;
    let host_key = input["hostId"]
        .as_str()
        .map(|v| resolve(&settings, v))
        .transpose()?;
    let key = host_key.as_deref();
    let id = input["deviceId"].as_str();
    match name {
        "device_list" => {
            let state = refresh(host, &settings, &json!({"retryHostId":key})).await?;
            let selected = |v: &&Value| key.is_none_or(|key| host_id(v) == key);
            let hosts = ["hosts", "easHosts", "simlockHosts"]
                .into_iter()
                .flat_map(|k| rows(&state, k))
                .filter(|v| key.is_none_or(|key| v["id"] == key))
                .collect::<Vec<_>>();
            let open = rows(&state, "sessions")
                .iter()
                .filter(selected)
                .filter(|v| v["threadId"] == *thread)
                .map(|v| json!({"hostId":v["hostId"],"deviceId":v["deviceId"]}))
                .collect::<Vec<_>>();
            let statuses = hosts
                .iter()
                .map(|v| (s(v, "id"), &state["hostStatuses"][s(v, "id")]))
                .collect::<BTreeMap<_, _>>();
            Ok(json!({"hosts":hosts,"hostStatuses":statuses,"open":open,
                "devices":rows(&state,"devices").iter().filter(selected).collect::<Vec<_>>()}))
        }
        "device_open" => {
            let state = refresh(host, &settings, &json!({"retryHostId":key})).await?;
            let device = target(&state, key, input)?;
            let cfg = configured(&settings, host_id(&device))?;
            ensure!(
                !is_remote(&cfg) || device["booted"] == true,
                "Ask the user to start this cloud session in the Device panel first"
            );
            let machine_cfg = if is_remote(&cfg) {
                local()
            } else {
                cfg.clone()
            };
            let machine = Machine::new(host, &machine_cfg)?;
            ensure!(
                tokio::task::spawn_blocking(move || tools::agent(&machine))
                    .await?
                    .is_some(),
                "Install agent-device in device settings"
            );
            let request = json!({"threadId":thread,"hostId":device["hostId"],"deviceId":device["id"],"platform":device["platform"]});
            let opened = open(host, &settings, &request).await?;
            let device = host
                .devices
                .device(host_id(&opened), s(&opened, "deviceId"))
                .context("Device not found")?;
            let (session, args) = launcher::target_args(host, &cfg, &device, thread)?;
            let path = host.devices.launchers.create(host, &opened)?;
            let public = args
                .iter()
                .skip(if is_remote(&cfg) { 2 } else { 0 })
                .collect::<Vec<_>>();
            let other = rows(&host.devices.state(&settings), "sessions")
                .iter()
                .filter(|v| {
                    v["deviceId"] == opened["deviceId"]
                        && v["hostId"] == opened["hostId"]
                        && v["threadId"] != *thread
                })
                .count();
            let mut help = format!(
                "Use {} for this device. Start with apps, open <app-id>, snapshot -i, then press <ref>. The command expires when this session closes.",
                machine::shell_word(&path)
            );
            if other > 0 {
                help.push_str(" Other threads also have this device open.");
            }
            Ok(
                json!({"device":device,"agentDevice":{"command":path,"targetArgs":public,"session":session},"quickStart":help}),
            )
        }
        "device_screenshot" => {
            let session = locate(&host.devices.state(&settings), thread, key, id)?;
            let shot = screenshot(host, &settings, &session).await?;
            locate(
                &host.devices.state(&settings),
                thread,
                Some(host_id(&session)),
                Some(s(&session, "deviceId")),
            )?;
            Ok(shot)
        }
        "device_close" => {
            let mut request = if id.is_some() {
                locate(&host.devices.state(&settings), thread, key, id)?
            } else {
                json!({"threadId":thread,"hostId":key})
            };
            request["shutdown"] = json!(flag(input, "shutdown"));
            close(host, &settings, &request).await?;
            Ok(json!({}))
        }
        _ => bail!("Unknown device tool"),
    }
}
