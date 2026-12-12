//! Ask Claude for subscription windows through its control protocol.
//! This path never sends a prompt or scans local conversation history.
use super::*;
use std::collections::BTreeMap;

async fn control(process: &mut Process, request: Value) -> Result<Value> {
    let key = id();
    process
        .send(json!({"type":"control_request","request_id":key,"request":request}))
        .await?;
    loop {
        let frame = process.next().await?;
        if frame["type"] == "control_response" && frame["response"]["request_id"] == key {
            ensure!(
                frame["response"]["subtype"] == "success",
                "Claude usage unavailable"
            );
            return Ok(frame["response"]["response"].clone());
        }
        if frame["type"] == "control_request" {
            process.send(json!({"type":"control_response","response":{"request_id":frame["request_id"],"subtype":"error","error":"No tool use during usage checks"}})).await?;
        }
    }
}

pub(super) fn contract(value: &Value) -> Value {
    let mut windows = vec![];
    let mut zero = false;
    for (key, window) in value.as_object().into_iter().flatten() {
        let (kind, label, duration) = match key.as_str() {
            "five_hour" => ("session", "Session".into(), 300),
            "seven_day" => ("weekly", "Weekly".into(), 10080),
            "extra_usage" if window["is_enabled"] == true => {
                zero = window["monthly_limit"].as_f64() == Some(0.);
                ("monthly", "Extra usage".into(), 43200)
            }
            id if id.starts_with("seven_day_") && id.len() <= 128 => {
                ("weekly", format!("Weekly · {}", &id[10..]), 10080)
            }
            _ => continue,
        };
        let Some(used) = window["utilization"].as_f64() else {
            continue;
        };
        let mut row = json!({"id":key,"kind":kind,"label":label,"windowDurationMins":duration,"usedPercent":used.clamp(0.,100.)});
        if let Some(at) = window["resets_at"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        {
            row["resetsAt"] = json!(at.to_utc().to_rfc3339());
        }
        windows.push(row);
    }
    let mut out = json!({"checkedAt":now(),"windows":windows});
    if zero {
        out["zeroSpendCap"] = json!(true);
    }
    if let Some(credits) = grants(&value["cedar_ember"]) {
        out["resetCredits"] = credits;
    }
    out
}

fn grants(block: &Value) -> Option<Value> {
    if block["eligible"] != true {
        return None;
    }
    let mut options = BTreeMap::new();
    let mut count = 0u64;
    let mut next = Value::Null;
    for grant in block["grants"].as_array()? {
        let Some(id) = grant["id"].as_str().filter(|s| {
            s.len() <= 40
                && !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        }) else {
            continue;
        };
        let Some(n) = grant["resets_left"]
            .as_u64()
            .filter(|n| *n > 0 && *n < 100000)
        else {
            continue;
        };
        if grant["paused"] == true || grant["usable_now"] != true {
            continue;
        }
        if !grant["ends_at"].is_null()
            && grant["ends_at"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .is_none_or(|t| t <= chrono::Utc::now())
        {
            continue;
        }
        let scopes = grant["clears"].as_array().map_or(&[][..], Vec::as_slice);
        let label = match grant["type"].as_str() {
            _ if grant["gives_back_weekly"] == true => "Fable reset",
            Some("weekly") => "Weekly reset",
            Some("session") => "5-hour reset",
            Some("full") => "Full reset",
            _ if scopes.len() == 1 && scopes[0] == "five_hour" => "5-hour reset",
            _ if !scopes.is_empty() && scopes.iter().all(|s| s != "five_hour") => "Weekly reset",
            _ => "Full reset",
        };
        let row = options.entry(label).or_insert_with(|| {
            let mut item =
                json!({"creditId":id,"label":label,"description":label,"availableCount":0});
            if grant["ends_at"].is_string() {
                item["expiresAt"] = grant["ends_at"].clone();
            }
            item
        });
        row["availableCount"] = json!(row["availableCount"].as_u64().unwrap_or_default() + n);
        count += n;
        if block["next_grant_id"] == id {
            next = grant.clone();
            row["creditId"] = json!(id);
        }
    }
    if next.is_null() {
        return Some(json!({"availableCount":0}));
    }
    let mut out = json!({"availableCount":count,"nextCreditId":next["id"],"options":options.into_values().collect::<Vec<_>>()});
    if next["ends_at"].is_string() {
        out["nextExpiresAt"] = next["ends_at"].clone();
    }
    Some(out)
}

fn direct(host: &Host, entry: &Instance) -> Result<(reqwest::Client, String, String, PathBuf)> {
    // The macOS CLI uses the keychain. Leave it under the CLI's control.
    ensure!(
        !cfg!(target_os = "macos") && entry.usage,
        "This installation manages subscription resets in Claude"
    );
    let home = limits::config_dir(&entry.profile).context("Missing provider directory")?;
    let info = limits::read_json(&home.join(".credentials.json")).context("Sign in to Claude")?;
    let bearer = required(&info["claudeAiOauth"], "accessToken")?
        .trim()
        .to_owned();
    let version = host
        .database
        .record("provider-version", &entry.version_key())?
        .context("Refresh Claude first")?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(18))
        .build()?;
    Ok((
        client,
        bearer,
        format!(
            "claude-cli/{} (external, cli)",
            version.as_str().context("Invalid version")?
        ),
        home,
    ))
}

async fn response(request: reqwest::RequestBuilder, token: &str, agent: &str) -> Result<Value> {
    let mut reply = request
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("user-agent", agent)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Claude API unavailable"))?;
    ensure!(
        reply.status().is_success(),
        "Claude declined this request (HTTP {})",
        reply.status().as_u16()
    );
    let mut out = vec![];
    while let Some(bytes) = reply
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Incomplete Claude response"))?
    {
        ensure!(
            out.len() + bytes.len() <= 512 * 1024,
            "Claude response too large"
        );
        out.extend_from_slice(&bytes);
    }
    serde_json::from_slice(&out).context("Invalid Claude response")
}

pub(super) async fn read(host: &Host, entry: &Instance) -> Result<Value> {
    let mut process = Process::launch(
        "claudeAgent",
        &entry.profile,
        &host.state.join("provider-setup"),
        "claude",
        &[
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--no-session-persistence",
            "--verbose",
            "--strict-mcp-config",
            "--tools",
            "",
        ],
    )?;
    let init = control(&mut process, json!({"subtype":"initialize"})).await?;
    let models: Vec<_> = init["models"]
        .as_array()
        .into_iter()
        .flatten()
        .take(200)
        .filter_map(|v| {
            let id = v["value"].as_str().filter(|s| s.len() <= 512)?;
            Some(json!({"slug":id,"name":v["displayName"].as_str().unwrap_or(id)}))
        })
        .collect();
    if !models.is_empty() {
        host.database
            .put("model-catalog", &entry.id, &json!(models))?;
    }
    let result = control(
        &mut process,
        json!({"subtype":"get_usage","skip_behaviors":true}),
    )
    .await?;
    process.done().await;
    let mut limits = contract(&result["rate_limits"]);
    if result["rate_limits_available"] != true {
        limits["unavailable"] = json!({"reason":"unsupported"});
    } else if let Ok((client, token, agent, _)) = direct(host, entry)
        && let Ok(usage) = response(
            client.get("https://api.anthropic.com/api/oauth/usage"),
            &token,
            &agent,
        )
        .await
        && let Some(credits) = grants(&usage["cedar_ember"])
    {
        limits["resetCredits"] = credits;
    }
    Ok(limits)
}

pub(super) async fn consume(
    host: &Host,
    entry: &Instance,
    grant: &str,
    request: &str,
) -> Result<String> {
    let (client, token, agent, home) = direct(host, entry)?;
    let path = if entry.profile["homePath"]
        .as_str()
        .is_some_and(|p| !p.is_empty())
        || std::env::var_os("CLAUDE_CONFIG_DIR").is_some()
    {
        home.join(".claude.json")
    } else {
        std::env::home_dir()
            .context("No home folder")?
            .join(".claude.json")
    };
    let settings = limits::read_json(&path).context("Sign in to Claude")?;
    let org = uuid::Uuid::parse_str(required(&settings["oauthAccount"], "organizationUuid")?)?;
    let url = format!("https://api.anthropic.com/api/organizations/{org}/reset_rate_limits");
    let result = response(
        client
            .post(url)
            .json(&json!({"program":"cedar_ember","grant_id":grant,"request_id":request})),
        &token,
        &agent,
    )
    .await?;
    Ok(match required(&result, "result")? {
        "reset" => "reset",
        "already_used" => "alreadyRedeemed",
        "not_limited" => "nothingToReset",
        "ineligible" => "noCredit",
        "cooldown" => bail!("Please retry after the cooldown"),
        _ => bail!("Reset not confirmed"),
    }
    .to_owned())
}
