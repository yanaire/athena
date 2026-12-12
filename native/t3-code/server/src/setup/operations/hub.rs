//! Usage-only HTTP accounts and CLIProxy. The upstream URL, verb and
//! headers for a redemption are constructed here, never by the RPC caller.
use super::*;
use crate::vault;
use reqwest::{Client, RequestBuilder};
use url::Url;

const MASK: &str = "••••••";
const BASE: &str = "https://chatgpt.com/backend-api/wham";
const REDEEM: uuid::Uuid = uuid::Uuid::from_bytes([
    0x6f, 0x1c, 0x2a, 0x9e, 0x2d, 0x4b, 0x4c, 0x1e, 0x9a, 0x7f, 0x3b, 0x8d, 0x5e, 0x0c, 0x1a, 0x42,
]);
const SNAPSHOTS: &str = "usage-sources";
fn secret_key(name: &str) -> String {
    format!("usage-source:{}", digest(name))
}

fn address(config: &Value) -> Result<Url> {
    let url = crate::mcp::settings::address(required(config, "url")?)?;
    ensure!(
        url.query().is_none() && url.as_str().len() <= 2048,
        "Use an endpoint without embedded parameters"
    );
    Ok(url)
}

pub(crate) fn protect(
    host: &Host,
    db: &rusqlite::Connection,
    before: &Value,
    settings: &mut Value,
) -> Result<()> {
    let old = &before["usageLimitSources"];
    let sources = &mut settings["usageLimitSources"];
    if let Some(map) = sources.as_object_mut() {
        ensure!(map.len() <= 64, "Too many usage sources");
        for (name, value) in map {
            let existed = &old[name];
            address(value)?;
            ensure!(
                matches!(value["kind"].as_str(), Some("cliproxy" | "http"))
                    && !name.is_empty()
                    && name.len() <= 128,
                "Invalid usage source"
            );
            let key = secret_key(name);
            match value.get("managementKey") {
                Some(Value::String(v)) if v == MASK => {
                    ensure!(
                        existed["managementKey"] == MASK
                            && value["url"] == existed["url"]
                            && value["kind"] == existed["kind"],
                        "Enter the management key again for the new endpoint"
                    );
                }
                Some(Value::String(v)) if !v.is_empty() => {
                    ensure!(
                        v.len() <= 16384 && !v.contains(['\0', '\r', '\n']),
                        "Invalid management key"
                    );
                    vault::set(host, db, &key, v)?;
                    value["managementKey"] = json!(MASK);
                }
                Some(v) if v.is_object() => {
                    required(v, "provider")?;
                    required(v, "reference")?;
                    vault::remove(db, &key)?;
                }
                Some(Value::Null | Value::String(_)) | None => {
                    vault::remove(db, &key)?;
                    value["managementKey"] = json!("");
                }
                _ => bail!("Invalid usage source credential"),
            }
            if existed != value {
                records::delete(db, SNAPSHOTS, name)?;
            }
        }
    }
    for name in old.as_object().into_iter().flat_map(|m| m.keys()) {
        if sources.get(name).is_none() {
            vault::remove(db, &secret_key(name))?;
            records::delete(db, SNAPSHOTS, name)?;
        }
    }
    Ok(())
}

struct Hub {
    http: Client,
    base: Url,
    key: String,
}
async fn read(req: RequestBuilder) -> Result<Value> {
    let mut response = req
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Usage source could not be reached"))?;
    ensure!(
        response.status().is_success(),
        "Usage source returned HTTP {}",
        response.status().as_u16()
    );
    let mut body = vec![];
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Could not read usage source"))?
    {
        ensure!(
            body.len() + chunk.len() <= 4 * 1024 * 1024,
            "Usage response too large"
        );
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).context("Usage response is not valid JSON")
}

impl Hub {
    async fn open(host: &Shared, id: &str, cfg: &Value) -> Result<Self> {
        ensure!(
            cfg.is_object() && cfg["enabled"] != false,
            "Usage source missing or disabled"
        );
        let mut base = address(cfg)?;
        let key = if cfg["managementKey"] == MASK {
            host.database
                .read(|db| vault::get(host, db, &secret_key(id)))?
                .context("Missing management key")?
        } else if cfg["managementKey"].is_object() {
            let copy = host.clone();
            let input = cfg["managementKey"].clone();
            tokio::task::spawn_blocking(move || crate::secrets::source::resolve(&copy, &input))
                .await??
        } else {
            String::new()
        };
        if cfg["kind"] == "cliproxy" {
            ensure!(!key.is_empty(), "Missing management key");
            let path = base
                .path()
                .trim_end_matches('/')
                .trim_end_matches("/management.html")
                .trim_end_matches('/');
            base.set_path(&format!("{path}/v0/management/"));
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?;
        Ok(Self { http, base, key })
    }
    async fn management(&self, path: &str, body: Option<&Value>) -> Result<Value> {
        let url = self.base.join(path)?;
        let req = if let Some(v) = body {
            self.http.post(url).json(v)
        } else {
            self.http.get(url)
        };
        read(req.bearer_auth(&self.key)).await
    }
    async fn accounts(&self) -> Result<Vec<Value>> {
        let reply = self.management("auth-files", None).await?;
        Ok(reply["files"]
            .as_array()
            .context("No hub accounts")?
            .iter()
            .filter(|x| x["disabled"] != true && x["auth_index"].is_string() && x["id"].is_string())
            .take(128)
            .cloned()
            .collect())
    }
    async fn request(&self, account: &Value, url: &str, body: Option<Value>) -> Result<Value> {
        let mut headers =
            json!({"Authorization":"Bearer $TOKEN$","Content-Type":"application/json"});
        if account["provider"] == "codex" {
            headers["OpenAI-Beta"] = json!("codex-1");
            headers["Originator"] = json!("Codex Desktop");
            if let Some(id) = account["id_token"]["chatgpt_account_id"].as_str() {
                headers["Chatgpt-Account-Id"] = json!(id);
            }
        } else if account["provider"] == "claude" {
            headers["anthropic-beta"] = json!("oauth-2025-04-20");
            headers["User-Agent"] = json!("claude-code/2.1.273");
        } else if account["provider"] == "xai" {
            headers["x-xai-token-auth"] = json!("xai-grok-cli");
            headers["x-grok-client-version"] = json!("1.0.77");
            headers["User-Agent"] = json!("grok-cli/1.0.77");
        }
        let mut data =
            json!({"auth_index":account["auth_index"],"method":"GET","url":url,"header":headers});
        if let Some(body) = body {
            data["method"] = json!("POST");
            data["data"] = json!(body.to_string());
        }
        let response = self.management("api-call", Some(&data)).await?;
        ensure!(
            response["status_code"]
                .as_u64()
                .is_some_and(|n| (200..300).contains(&n)),
            "Provider declined the hub request"
        );
        serde_json::from_str(required(&response, "body")?).context("Invalid hub response")
    }
    async fn quotas(&self) -> Result<Vec<Value>> {
        let mut query = self.http.get(self.base.clone());
        if !self.key.is_empty() {
            query = query.bearer_auth(&self.key);
        }
        let results = read(query).await?;
        ensure!(results["version"] == 1, "Unsupported quota format");
        results["accounts"].as_array().context("Missing quotas")?.iter().take(128).map(|a|{
            let mut entry=json!({"id":required(a,"id")?,"label":required(a,"label")?});
            if let Ok(instance)=required(a,"providerInstanceId"){entry["providerInstanceId"]=json!(instance);}
            let windows=a["windows"].as_array().context("Invalid quota windows")?.iter().take(64).map(|w|{
                let kind=required(w,"kind")?;
                ensure!(matches!(kind,"session"|"weekly"|"monthly"|"other"),"Unexpected quota window");
                let used=w["usedPercent"].as_f64().context("Missing quota")?;
                let mut window=json!({"id":required(w,"id")?,"kind":kind,"label":required(w,"label")?,"usedPercent":used.clamp(0.,100.)});
                if let Some(dt)=w["resetsAt"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()){
                    window["resetsAt"]=json!(dt.to_utc().to_rfc3339());
                }
                Ok(window)
            }).collect::<Result<Vec<_>>>()?;
            entry["windows"]=json!(windows);
            Ok(entry)
        }).collect()
    }
    async fn allowance(&self, account: &Value) -> Result<Value> {
        match required(account, "provider")? {
            "codex" => {
                let response = self
                    .request(account, &format!("{BASE}/usage"), None)
                    .await?;
                let window = |key: &str| {
                    let v = &response["rate_limit"][key];
                    json!({"usedPercent":v["used_percent"],"resetsAt":v["reset_at"],
                        "windowDurationMins":v["limit_window_seconds"].as_u64().map(|n|n/60)})
                };
                let mut limits = limits::codex(
                    &json!({"rateLimits":{"planType":response["plan_type"],
                    "primary":window("primary_window"),"secondary":window("secondary_window")}}),
                    None,
                )
                .context("Missing Codex limits")?;
                if let Ok(list) = self
                    .request(account, &format!("{BASE}/rate-limit-reset-credits"), None)
                    .await
                {
                    let mut live = list["credits"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| {
                            if v["reset_type"] != "codex_rate_limits" || v["status"] != "available"
                            {
                                return None;
                            }
                            let at =
                                chrono::DateTime::parse_from_rfc3339(v["expires_at"].as_str()?)
                                    .ok()?;
                            if at <= chrono::Utc::now() {
                                return None;
                            }
                            Some((at, v["id"].as_str()?))
                        })
                        .collect::<Vec<_>>();
                    live.sort_unstable();
                    let mut credits = json!({"availableCount":live.len()});
                    if let Some((time, id)) = live.first() {
                        credits["nextCreditId"] = json!(id);
                        credits["nextExpiresAt"] = json!(time.to_utc().to_rfc3339());
                    }
                    limits["resetCredits"] = credits;
                }
                Ok(limits)
            }
            "claude" => Ok(claude::contract(
                &self
                    .request(account, "https://api.anthropic.com/api/oauth/usage", None)
                    .await?,
            )),
            "xai" => {
                let result = self
                    .request(
                        account,
                        "https://cli-chat-proxy.grok.com/v1/billing?format=credits",
                        None,
                    )
                    .await?;
                let period = &result["config"]["currentPeriod"];
                let read = |key: &str| {
                    period[key]
                        .as_str()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                };
                let (kind, label) = match period["type"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_start_matches("USAGE_PERIOD_TYPE_")
                {
                    "WEEKLY" => ("weekly", "Weekly"),
                    "MONTHLY" => ("monthly", "Monthly"),
                    _ => ("other", "Subscription"),
                };
                let duration = read("start")
                    .zip(read("end"))
                    .map(|(a, b)| (b - a).num_minutes())
                    .filter(|m| *m > 0);
                let usage = result["config"]["creditUsagePercent"]
                    .as_f64()
                    .or_else(|| (kind != "other" && duration.is_some()).then_some(0.));
                let mut windows = Vec::new();
                if let Some(value) = usage {
                    let mut window = json!({"id":"subscription","kind":kind,"label":label,"usedPercent":value.clamp(0.,100.)});
                    if let Some(end) = read("end") {
                        window["resetsAt"] = json!(end.to_utc().to_rfc3339());
                    }
                    if let Some(duration) = duration {
                        window["windowDurationMins"] = json!(duration);
                    }
                    windows.push(window);
                }
                Ok(json!({"checkedAt":now(),"windows":windows}))
            }
            _ => bail!("Unsupported hub provider"),
        }
    }

    async fn snapshot(&self, kind: &str) -> Result<Value> {
        if kind == "http" {
            return Ok(json!({"quotaAccounts":self.quotas().await?}));
        }
        let accounts = self.accounts().await?;
        let mut unknown = std::collections::BTreeSet::new();
        let rows = accounts
            .into_iter()
            .filter_map(|a| {
                let driver = match a["provider"].as_str()? {
                    "codex" => "codex",
                    "claude" => "claudeAgent",
                    "xai" => "grok",
                    name => {
                        unknown.insert(name.to_owned());
                        return None;
                    }
                };
                Some((a, driver.to_owned()))
            })
            .collect::<Vec<_>>();
        let values=futures_util::stream::iter(rows).map(|(a,driver)|async move{
            let mut item=json!({"id":a["id"],"driver":driver});
            for (v,key) in [(&a["email"],"email"),(&a["id_token"]["chatgpt_account_id"],"workspaceId"),(&a["id_token"]["plan_type"],"plan")]{
                if let Some(text)=v.as_str().map(str::trim).filter(|s|!s.is_empty()&&s.len()<=256){item[key]=json!(text);}
            }
            let models=format!("auth-files/models?name={}",url::form_urlencoded::byte_serialize(a["id"].as_str().unwrap_or_default().as_bytes()).collect::<String>());
            let (limits,model_list)=tokio::join!(self.allowance(&a),tokio::time::timeout(Duration::from_secs(2),self.management(&models,None)));
            if let Ok(Ok(names))=model_list{
                item["models"]=json!(names["models"].as_array().into_iter().flatten().filter_map(|m|m["id"].as_str()).map(str::trim).filter(|v|!v.is_empty()&&v.len()<512).take(256).collect::<Vec<_>>());
            }
            item["usageLimits"]=limits.unwrap_or_else(|_|json!({"checkedAt":now(),"windows":[],"unavailable":{"reason":"probeFailed"}}));
            item
        }).buffered(8).collect::<Vec<_>>().await;
        Ok(json!({"accounts":values,"unreadProviders":unknown}))
    }
}

pub(super) async fn refresh(host: &Shared, settings: &Value, reload: bool) {
    let entries = settings["usageLimitSources"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.iter())
        .filter(|(_, v)| v["enabled"] != false && (reload || !v["managementKey"].is_object()))
        .map(|(id, cfg)| (id.to_owned(), cfg.clone()))
        .collect::<Vec<_>>();
    futures_util::stream::iter(entries).for_each_concurrent(4,|(name,value)|async move{
        let (id,cfg)=(&name,&value);
        let Ok(url)=address(cfg)else{return;};
        let kind=cfg["kind"].as_str().unwrap_or("http");
        let label=cfg["label"].as_str().unwrap_or_else(||url.host_str().unwrap_or(kind));
        let mut snapshot=json!({"id":id,"label":label,"kind":kind,"origin":url.origin().ascii_serialization(),"endpoint":url.as_str(),"checkedAt":now(),"accounts":[]});
        let query=async{Hub::open(host,id,cfg).await?.snapshot(kind).await};
        if let Ok(Ok(Value::Object(data)))=tokio::time::timeout(Duration::from_secs(32),query).await{
            snapshot.as_object_mut().unwrap().extend(data);
        }else{snapshot["error"]=json!("Usage source unavailable");}
        let _=host.database.edit_records(|db|{
            if providers::stored(db)?["usageLimitSources"][id]==*cfg{records::put(db,SNAPSHOTS,id,&snapshot)?;}
            Ok(())
        });
    }).await;
}

pub(super) async fn consume(host: &Shared, input: &Value) -> Result<Value> {
    let (id, account, credit) = (
        required(input, "sourceId")?,
        required(input, "accountId")?,
        required(input, "creditId")?,
    );
    let settings = host.database.settings()?;
    let cfg = &settings["usageLimitSources"][id];
    ensure!(
        cfg["kind"] == "cliproxy" && cfg["enabled"] != false,
        "Select an enabled CLIProxy source"
    );
    let hub = Hub::open(host, id, cfg).await?;
    let account = hub
        .accounts()
        .await?
        .into_iter()
        .find(|a| a["id"] == account && a["provider"] == "codex")
        .context("Account unavailable")?;
    let scope = account["id_token"]["chatgpt_account_id"]
        .as_str()
        .unwrap_or(required(&account, "id")?);
    let request_id = uuid::Uuid::new_v5(&REDEEM, format!("{scope}:{credit}").as_bytes());
    let data = json!({"redeem_request_id":request_id.to_string(),"credit_id":credit});
    let response = hub
        .request(
            &account,
            &format!("{BASE}/rate-limit-reset-credits/consume"),
            Some(data),
        )
        .await?;
    let outcome = match required(&response, "code")? {
        "reset" => "reset",
        "nothing_to_reset" => "nothingToReset",
        "already_redeemed" => "alreadyRedeemed",
        "no_credit" => "noCredit",
        _ => bail!("Unexpected credit response"),
    };
    let mut result = json!({"outcome":outcome});
    if matches!(outcome, "reset" | "alreadyRedeemed")
        && hub
            .management(
                "reset-quota",
                Some(&json!({"auth_index":account["auth_index"]})),
            )
            .await
            .is_err()
    {
        result["warning"] = json!("Reset granted. The hub cooldown could not be cleared.");
    }
    host.database.delete(SNAPSHOTS, id)?;
    host.database.config_changes.send_modify(|rev| *rev += 1);
    Ok(result)
}
