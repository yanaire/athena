use super::*;

const BASE_PATH: &str = "/v1/agent-device";
#[derive(Clone)]
pub(super) struct Gateway {
    client: Client,
    pub url: String,
    pub token: String,
    source: &'static str,
}
fn from_env() -> Option<(String, String)> {
    let url = env::var("AGENT_DEVICE_DAEMON_BASE_URL").ok()?;
    let gateway = origin(url.trim().trim_end_matches('/').strip_suffix(BASE_PATH)?).ok()?;
    let token = env::var("AGENT_DEVICE_DAEMON_AUTH_TOKEN").ok()?;
    check_token(&token).ok()?;
    Some((gateway, token.trim().to_owned()))
}
impl Gateway {
    pub async fn new(host: &Shared, config: &Value) -> Result<Self> {
        let local = from_env();
        let url = if let Some(raw) = config["gatewayUrl"].as_str() {
            origin(raw)?
        } else {
            local
                .as_ref()
                .context("Enter a Simlock gateway URL")?
                .0
                .clone()
        };
        let (token, source) = if let Some(token) = credential(host, config, "agentToken").await? {
            (token, "settings")
        } else {
            (
                local
                    .filter(|v| v.0 == url)
                    .context("Enter an agent token for this Simlock gateway")?
                    .1,
                "env",
            )
        };
        Ok(Self {
            url,
            token,
            source,
            client: client()?,
        })
    }
    pub fn base(&self) -> String {
        format!("{}{BASE_PATH}", self.url)
    }
    pub fn route(&self, id: &str) -> String {
        format!("{}/v1/leases/{}", self.url, escape(id))
    }
    async fn get(&self, path: &str) -> Result<Value> {
        response(
            self.client
                .get(format!("{}{path}", self.url))
                .bearer_auth(&self.token),
        )
        .await
    }
    pub async fn renew(&self, id: &str) -> Result<bool> {
        let res = self
            .client
            .post(format!("{}/renew", self.route(id)))
            .bearer_auth(&self.token)
            .send()
            .await?;
        if res.status().as_u16() == 404 {
            return Ok(false);
        }
        ensure!(res.status().is_success(), "Simlock renewal failed");
        Ok(true)
    }
    pub async fn stop(&self, id: &str) -> Result<()> {
        let res = self
            .client
            .delete(self.route(id))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| anyhow!("Simlock release failed"))?;
        ensure!(
            res.status().is_success() || res.status().as_u16() == 404,
            "Simlock release failed"
        );
        Ok(())
    }
}
pub(super) async fn identity(host: &Shared, config: &Value, entered: bool) -> Result<Value> {
    let api = Gateway::new(host, config).await?;
    let who = api.get("/v1/identity").await?;
    ensure!(
        who["role"] == "agent",
        "Simlock requires a token with the agent role"
    );
    Ok(
        json!({"gatewayUrl":api.url,"signedInAs":required(&who,"name")?,"tokenSource":if entered{"entered"}else{api.source}}),
    )
}
fn escape(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}
fn compatible(value: &Value) -> bool {
    value.is_null() || matches!(value.as_str(), Some("phone" | "tablet"))
}
fn merge(config: &Value, catalog: &Value, status: &Value) -> Vec<Value> {
    let mut devices = BTreeMap::new();
    let mut add = |platform: &str, model: &str, version: &str, physical: bool| {
        if !matches!(platform, "android" | "ios")
            || !machine::identifier(model)
            || !machine::identifier(version)
            || devices.len() >= 2048
        {
            return;
        }
        let suffix = if physical {
            format!("@{}", escape(version))
        } else {
            String::new()
        };
        let key = format!("simlock:{platform}{suffix}:{model}");
        if key.len() > 256 {
            return;
        }
        let version = format!(
            "{} {version}",
            if platform == "ios" { "iOS" } else { "Android" }
        );
        devices.insert(
            key.clone(),
            json!({"hostId":config["id"],"id":key,"platform":platform,"name":model,
            "version":version,"booted":false,"physical":physical}),
        );
    };
    for p in rows(catalog, "platforms") {
        if p["virtualDevices"] == false {
            continue;
        }
        for (name, runtimes) in p["modelRuntimes"].as_object().into_iter().flatten() {
            if !compatible(&p["modelClasses"][name])
                || p["modelWorkers"][name]
                    .as_array()
                    .is_some_and(Vec::is_empty)
            {
                continue;
            }
            if let Some(os) = runtimes
                .as_array()
                .and_then(|a| a.last())
                .and_then(Value::as_str)
            {
                add(s(p, "platform"), name, os, false);
            }
        }
    }
    let workers: HashSet<_> = rows(status, "workers")
        .iter()
        .filter(|v| v["connection"] == "connected" && v["drained"] != true)
        .map(|v| s(v, "id"))
        .collect();
    for p in rows(status, "devices") {
        if p["physical"] != true
            || !compatible(&p["class"])
            || !matches!(s(p, "state"), "ready" | "leased" | "reclaiming")
        {
            continue;
        }
        if p["workerId"].is_string() && !workers.contains(s(p, "workerId")) {
            continue;
        }
        let spec = &p["spec"];
        add(
            s(spec, "platform"),
            s(spec, "model"),
            s(spec, "osVersion"),
            true,
        );
    }
    devices.into_values().collect()
}
pub(super) async fn catalog(host: &Shared, config: &Value) -> Result<Vec<Value>> {
    let api = Gateway::new(host, config).await?;
    let (catalog, status) = tokio::join!(api.get("/v1/catalog"), api.get("/v1/status"));
    let catalog = catalog?;
    ensure!(catalog["platforms"].is_array(), "Invalid Simlock catalog");
    Ok(merge(config, &catalog, &status.unwrap_or(Value::Null)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_only_shows_available_models_and_connected_phones() {
        let items = merge(
            &json!({"id":"pool"}),
            &json!({"platforms":[{"platform":"android","modelRuntimes":{"Pixel":["15","16"],"Watch":["1"],"Old":["1"]},
            "modelClasses":{"Watch":"watch"},"modelWorkers":{"Old":[]}}]}),
            &json!({"workers":[{"id":"a","connection":"connected"}],
            "devices":[{"physical":true,"state":"ready","spec":{"platform":"ios","model":"iPhone","osVersion":"26.1 beta"},"workerId":"a"},
                       {"physical":true,"state":"ready","spec":{"platform":"ios","model":"Other","osVersion":"26.1"},"workerId":"b"}]}),
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["version"], "Android 16");
        assert_eq!(items[1]["id"], "simlock:ios@26.1%20beta:iPhone");
    }
}
