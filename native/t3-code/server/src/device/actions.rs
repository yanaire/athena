use super::*;
use machine::Machine;

fn choice<'a>(v: &'a str, values: &[&str]) -> Result<&'a str> {
    ensure!(values.contains(&v), "Invalid device option");
    Ok(v)
}
fn value(input: &Value) -> &str {
    s(input, "value")
}
pub(super) fn application(input: &Value) -> Result<&str> {
    let id = required(input, "appId")?;
    ensure!(
        machine::identifier(id)
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "Invalid app id"
    );
    Ok(id)
}
pub(super) fn target_url(input: &Value) -> Result<&str> {
    let raw = required(input, "url")?;
    let url = url::Url::parse(raw)?;
    ensure!(
        raw.len() <= 4096
            && !raw.chars().any(char::is_control)
            && !matches!(
                url.scheme(),
                "file" | "javascript" | "data" | "content" | "intent"
            ),
        "Unsupported link"
    );
    Ok(raw)
}
fn coordinates(input: &Value) -> Result<(f64, f64)> {
    let lat = input["latitude"]
        .as_f64()
        .filter(|v| (-90.0..=90.).contains(v))
        .context("Invalid latitude")?;
    let lon = input["longitude"]
        .as_f64()
        .filter(|v| (-180.0..=180.).contains(v))
        .context("Invalid longitude")?;
    Ok((lat, lon))
}
const TOGGLES: &[(&str, &str)] = &[
    ("reduceMotion", "reduce-motion"),
    ("increaseContrast", "increase-contrast"),
    ("reduceTransparency", "reduce-transparency"),
    ("showBorders", "show-borders"),
    ("voiceOver", "voiceover"),
];
fn toggle(input: &Value) -> Result<bool> {
    input["value"].as_bool().context("Missing toggle value")
}
fn ax(machine: &Machine, serial: &str, arguments: &[&str]) -> Result<String> {
    let helper = tools::helper(machine, "simax/serve-sim-ax-settings").context("Helper missing")?;
    let mut args = vec!["spawn", &helper];
    args.extend_from_slice(arguments);
    machine.sim(serial, &args)
}
fn ios(m: &Machine, serial: &str, input: &Value) -> Result<()> {
    let sim = |args: &[&str]| m.sim(serial, args);
    let v = value(input);
    match s(input, "type") {
        "setAppearance" => {
            sim(&["ui", "appearance", choice(v, &["dark", "light"])?])?;
        }
        "setTextSize" => {
            let name = match v {
                "small" => "small",
                "default" => "large",
                "large" => "extra-extra-large",
                "extra-large" => "accessibility-large",
                _ => bail!("Invalid text size"),
            };
            sim(&["ui", "content_size", name])?;
        }
        "setToggle" => {
            let active = toggle(input)?;
            let (_, key) = TOGGLES
                .iter()
                .find(|p| p.0 == s(input, "setting"))
                .context("Action unsupported")?;
            if *key == "increase-contrast" {
                sim(&[
                    "ui",
                    "increase_contrast",
                    if active { "enabled" } else { "disabled" },
                ])?;
            } else {
                ax(m, serial, &["set", key, if active { "on" } else { "off" }])?;
            }
        }
        "setLiquidGlass" => {
            ax(
                m,
                serial,
                &["set", "liquid-glass", choice(v, &["clear", "tinted"])?],
            )?;
        }
        "setColorFilter" => {
            ax(
                m,
                serial,
                &[
                    "set",
                    "color-filter",
                    choice(
                        v,
                        &["none", "red-green", "green-red", "blue-yellow", "grayscale"],
                    )?,
                ],
            )?;
        }
        "setLocation" => {
            let (lat, lon) = coordinates(input)?;
            sim(&["location", "set", &format!("{lat},{lon}")])?;
        }
        "clearLocation" => {
            sim(&["location", "clear"])?;
        }
        "setPermission" => {
            let app = application(input)?;
            let permission = choice(
                s(input, "permission"),
                &[
                    "location",
                    "camera",
                    "microphone",
                    "photos",
                    "contacts",
                    "calendar",
                    "reminders",
                    "notifications",
                    "motion",
                    "media-library",
                    "faceid",
                ],
            )?;
            let decision = choice(s(input, "decision"), &["grant", "revoke", "reset"])?;
            if permission == "notifications" {
                let helper = tools::helper(m, "serve-sim.js").context("Helper missing")?;
                m.text(
                    "node",
                    &[
                        &helper,
                        "permissions",
                        decision,
                        permission,
                        app,
                        "-d",
                        serial,
                    ],
                )?;
            } else {
                sim(&["privacy", decision, permission, app])?;
            }
        }
        "openUrl" => {
            sim(&["openurl", target_url(input)?])?;
        }
        "launchApp" => {
            sim(&["launch", application(input)?])?;
        }
        "terminateApp" => {
            sim(&["terminate", application(input)?])?;
        }
        "sendPush" => {
            let mut p = input["payload"].clone();
            if let Some(text) = p.as_str() {
                p = serde_json::from_str(text).unwrap_or_else(|_| json!({"aps":{"alert":text}}));
            }
            ensure!(
                p.is_object() && p.to_string().len() <= 1024 * 1024,
                "Invalid push payload"
            );
            m.run(
                "xcrun",
                &["simctl", "push", serial, application(input)?, "-"],
                &serde_json::to_vec(&p)?,
                16,
            )?;
        }
        _ => bail!("Action unsupported"),
    }
    Ok(())
}
fn permissions(key: &str) -> Result<&'static [&'static str]> {
    Ok(match key {
        "camera" => &["CAMERA"],
        "microphone" => &["RECORD_AUDIO"],
        "photos" => &["READ_MEDIA_IMAGES", "READ_EXTERNAL_STORAGE"],
        "contacts" => &["READ_CONTACTS", "WRITE_CONTACTS"],
        "calendar" => &["READ_CALENDAR", "WRITE_CALENDAR"],
        "location" => &["ACCESS_COARSE_LOCATION", "ACCESS_FINE_LOCATION"],
        "notifications" => &["POST_NOTIFICATIONS"],
        "motion" => &["ACTIVITY_RECOGNITION"],
        _ => bail!("Action unsupported"),
    })
}
fn android(m: &Machine, serial: &str, input: &Value) -> Result<()> {
    let shell = |args: &[&str]| m.shell(serial, args);
    let v = value(input);
    match s(input, "type") {
        "setAppearance" => {
            shell(&[
                "cmd",
                "uimode",
                "night",
                if choice(v, &["dark", "light"])? == "dark" {
                    "yes"
                } else {
                    "no"
                },
            ])?;
        }
        "setTextSize" => {
            let scale = match v {
                "small" => "0.85",
                "default" => "1.0",
                "large" => "1.15",
                "extra-large" => "1.3",
                _ => bail!("Invalid text size"),
            };
            shell(&["settings", "put", "system", "font_scale", scale])?;
        }
        "setToggle" if input["setting"] == "networkEnabled" => {
            let action = if toggle(input)? { "enable" } else { "disable" };
            for net in ["wifi", "data"] {
                shell(&["svc", net, action])?;
            }
        }
        "setToggle" if input["setting"] == "reduceMotion" => {
            let scale = if toggle(input)? { "0" } else { "1" };
            for key in [
                "animator_duration_scale",
                "transition_animation_scale",
                "window_animation_scale",
            ] {
                shell(&["settings", "put", "global", key, scale])?;
            }
        }
        "setOrientation" => {
            let mut index = [
                "portrait",
                "landscape_left",
                "portrait_upside_down",
                "landscape_right",
            ]
            .iter()
            .position(|kind| *kind == v)
            .context("Invalid orientation")?;
            let native = shell(&["wm", "size"]).unwrap_or_default();
            if let Some((w, h)) = native
                .split_whitespace()
                .last()
                .and_then(|size| size.split_once('x'))
                && w.parse::<u32>().unwrap_or(0) > h.parse::<u32>().unwrap_or(u32::MAX)
            {
                index = (index + 3) % 4;
            }
            let gravity = ["0:9.81:0", "9.81:0:0", "0:-9.81:0", "-9.81:0:0"][index];
            let _ = m.adb(serial, &["emu", "sensor", "set", "acceleration", gravity]);
            shell(&["cmd", "window", "user-rotation", "lock", &index.to_string()])?;
        }
        "setLocation" => {
            let (lat, lon) = coordinates(input)?;
            m.adb(
                serial,
                &["emu", "geo", "fix", &lon.to_string(), &lat.to_string()],
            )?;
        }
        "clearLocation" => {}
        "setPermission" => {
            let app = application(input)?;
            let decision = choice(s(input, "decision"), &["grant", "revoke", "reset"])?;
            let mut changed = false;
            for permission in permissions(s(input, "permission"))? {
                let key = format!("android.permission.{permission}");
                changed |= shell(&[
                    "pm",
                    if decision == "grant" {
                        "grant"
                    } else {
                        "revoke"
                    },
                    app,
                    &key,
                ])
                .is_ok();
            }
            ensure!(changed, "The app does not support that permission");
        }
        "openUrl" => {
            shell(&[
                "am",
                "start",
                "-a",
                "android.intent.action.VIEW",
                "-d",
                target_url(input)?,
            ])?;
        }
        "launchApp" => {
            shell(&[
                "monkey",
                "-p",
                application(input)?,
                "-c",
                "android.intent.category.LAUNCHER",
                "1",
            ])?;
        }
        "terminateApp" => {
            shell(&["am", "force-stop", application(input)?])?;
        }
        _ => bail!("Action unsupported"),
    }
    Ok(())
}
fn details(m: &Machine, device: &Value, prior: &Value) -> Value {
    let serial = s(device, "id");
    let mut settings = prior["settings"].clone();
    if !settings.is_object() {
        settings = json!({});
    }
    let mut app = prior["foregroundApp"].clone();
    if device["platform"] == "ios" {
        for (name, k) in [
            ("appearance", "appearance"),
            ("content_size", "textSize"),
            ("increase_contrast", "increaseContrast"),
        ] {
            if let Ok(answer) = m.sim(serial, &["ui", name]) {
                let answer = answer.to_lowercase();
                settings[k] = match name {
                    "appearance" if matches!(answer.as_str(), "light" | "dark") => json!(answer),
                    "content_size" => json!(match answer.as_str() {
                        "small" | "extra-small" | "medium" => "small",
                        a if a.starts_with("accessibility") => "extra-large",
                        a if a.contains("extra") => "large",
                        _ => "default",
                    }),
                    "increase_contrast" => json!(answer == "enabled"),
                    _ => continue,
                };
            }
        }
        if let Ok(raw) = ax(m, serial, &["status"])
            && let Ok(v) = serde_json::from_str::<Value>(&raw)
        {
            for (field, key) in TOGGLES {
                if let Some(v) = v[*field].as_bool().or(v[*key].as_bool()) {
                    settings[*field] = json!(v);
                }
            }
        }
    } else {
        let read = |args: &[&str]| m.shell(serial, args).unwrap_or_default();
        let get = |scope: &str, key: &str| read(&["settings", "get", scope, key]);
        if let Some(mode) = read(&["cmd", "uimode", "night"])
            .split_whitespace()
            .last()
            .filter(|m| matches!(*m, "yes" | "no"))
        {
            settings["appearance"] = json!(if mode == "yes" { "dark" } else { "light" });
        }
        if let Ok(scale) = get("system", "font_scale").parse::<f32>() {
            settings["textSize"] = json!(if scale <= 0.9 {
                "small"
            } else if scale >= 1.25 {
                "extra-large"
            } else if scale >= 1.1 {
                "large"
            } else {
                "default"
            });
        }
        if let Ok(scale) = get("global", "animator_duration_scale").parse::<f32>() {
            settings["reduceMotion"] = json!(scale == 0.);
        }
        let wifi = get("global", "wifi_on");
        let data = get("global", "mobile_data");
        if matches!(wifi.as_str(), "0" | "1") || matches!(data.as_str(), "0" | "1") {
            settings["networkEnabled"] = json!(wifi == "1" || data == "1");
        }
        let activity = read(&["dumpsys", "activity", "activities"]);
        if let Some(current) = activity
            .lines()
            .find(|l| l.contains("mResumedActivity") || l.contains("topResumedActivity"))
            .and_then(|line| {
                line.split_whitespace()
                    .find_map(|word| word.split_once('/').map(|v| v.0))
            })
            .filter(|v| machine::identifier(v))
        {
            app = json!({"id":current});
        }
    }
    json!({"deviceId":serial,"hostId":device["hostId"],"settings":settings,"foregroundApp":app,"readAt":now()})
}
fn reflect(row: &mut Value, input: &Value) {
    let v = input["value"].clone();
    match s(input, "type") {
        "setAppearance" => row["settings"]["appearance"] = v,
        "setTextSize" => row["settings"]["textSize"] = v,
        "setToggle" => row["settings"][s(input, "setting")] = v,
        "setLiquidGlass" => row["settings"]["liquidGlass"] = v,
        "setColorFilter" => row["settings"]["colorFilter"] = v,
        "setOrientation" => row["settings"]["orientation"] = v,
        "setLocation" => {
            row["settings"]["location"] =
                json!({"latitude":input["latitude"],"longitude":input["longitude"]})
        }
        "clearLocation" => row["settings"]["location"] = Value::Null,
        "launchApp" => row["foregroundApp"] = json!({"id":input["appId"]}),
        "terminateApp" if row["foregroundApp"]["id"] == input["appId"] => {
            row["foregroundApp"] = Value::Null
        }
        _ => {}
    }
}
pub(super) async fn perform(
    host: &Shared,
    settings: &Value,
    input: &Value,
    change: bool,
) -> Result<Value> {
    let gate = host.devices.gate(host_id(input));
    let _guard = gate.lock().await;
    let (cfg, d) = identify(host, settings, input).await?;
    ensure!(d["booted"] == true, "Device is not running");
    let key = (host_id(input).to_owned(), s(&d, "id").to_owned());
    let mut prior = lock(&host.devices.cache)
        .details
        .get(&key)
        .cloned()
        .unwrap_or_else(|| json!({"settings":{}}));
    let outcome = if is_remote(&cfg) {
        if change {
            cloud::action(host, &cfg, &d, input).await?;
            reflect(&mut prior, input);
        }
        json!({"hostId":key.0,"deviceId":key.1,"settings":prior["settings"],"foregroundApp":prior["foregroundApp"],"readAt":now()})
    } else {
        let m = Machine::new(host, &cfg)?;
        let args = input.clone();
        let platform = d["platform"].clone();
        tokio::task::spawn_blocking(move || -> Result<Value> {
            if change {
                let result = if platform == "ios" {
                    ios(&m, s(&d, "id"), &args)
                } else {
                    android(&m, s(&d, "id"), &args)
                };
                if let Err(e) = result {
                    if matches!(
                        e.to_string().as_str(),
                        "Helper missing" | "Action unsupported"
                    ) {
                        bail!("{}:{}", platform.as_str().unwrap_or_default(), e);
                    }
                    return Err(e);
                }
                if platform != "android" || args["type"] != "clearLocation" {
                    reflect(&mut prior, &args);
                }
            }
            Ok(details(&m, &d, &prior))
        })
        .await??
    };
    host.devices.update(|c| {
        c.details.insert(key, outcome.clone());
    });
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_settings_and_links_are_rejected() {
        for invalid in [
            "javascript:alert(1)",
            "file:///private/file",
            "data:text/html,hi",
            "broken",
        ] {
            assert!(target_url(&json!({"url":invalid})).is_err());
        }
        assert!(target_url(&json!({"url":"demo://app/1"})).is_ok());
        assert!(application(&json!({"appId":"demo; rm"})).is_err());
        assert!(coordinates(&json!({"latitude":90.1,"longitude":0})).is_err());
    }
}
