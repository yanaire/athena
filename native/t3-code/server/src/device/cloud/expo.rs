//! Bound every simulator run at Expo as well as at the local host.
use super::*;
use std::fs;
const API: &str = "https://api.expo.dev/graphql";
const DOCUMENTS: &str = include_str!("../../../contracts/expo.graphql");

#[derive(Clone)]
pub(super) struct Expo {
    client: Client,
    url: String,
    secret: String,
    source: &'static str,
}
impl Expo {
    pub async fn new(host: &Shared, cfg: &Value) -> Result<Self> {
        let access = credential(host, cfg, "accessToken").await?;
        let (secret, source) = if let Some(token) = access {
            (token, "settings")
        } else if let Some(token) = env::var("EXPO_TOKEN").ok().filter(|v| !v.trim().is_empty()) {
            (token, "env")
        } else {
            let session = env::home_dir()
                .map(|dir| dir.join(".expo/state.json"))
                .and_then(|p| fs::read(p).ok())
                .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
                .and_then(|v| v["auth"]["sessionSecret"].as_str().map(str::to_owned))
                .context("Set an Expo access token, EXPO_TOKEN or sign in with eas login")?;
            (session, "eas-login")
        };
        check_token(&secret)?;
        let url = API.to_owned();
        #[cfg(debug_assertions)]
        let url = if let Ok(test) = env::var("T3_RUST_EXPO_TEST_URL") {
            ensure!(
                source == "settings" && endpoint(&test)?.host_str() == Some("127.0.0.1"),
                "Only isolated local test credentials are permitted"
            );
            test
        } else {
            url
        };
        Ok(Self {
            client: client()?,
            url,
            secret: secret.trim().into(),
            source,
        })
    }
    async fn query(&self, operation: &str, variables: Value) -> Result<Value> {
        let query = DOCUMENTS
            .split("\n\n")
            .find(|doc| {
                doc.split_whitespace()
                    .nth(1)
                    .and_then(|v| v.split('(').next())
                    == Some(operation)
            })
            .context("Unknown Expo operation")?;
        let req = self
            .client
            .post(&self.url)
            .json(&json!({"operationName":operation,"query":query,"variables":variables}));
        let req = if self.source == "eas-login" {
            req.header("expo-session", &self.secret)
        } else {
            req.bearer_auth(&self.secret)
        };
        let mut reply = response(req).await?;
        ensure!(
            rows(&reply, "errors").is_empty() && reply["data"].is_object(),
            "Expo declined {operation}"
        );
        Ok(reply["data"].take())
    }
    pub async fn create(&self, cfg: &Value, row: &Value, platform: &str) -> Result<String> {
        let vars = json!({"input":{"appId":row["appId"],"platform":platform.to_ascii_uppercase(),"type":"AGENT_DEVICE",
            "name":row["name"],"maxRunTimeMinutes":cfg["maxSessionMinutes"].as_u64().unwrap_or(30),
            "maxIdleTimeMinutes":cfg["idleMinutes"].as_u64().unwrap_or(10),"corsOrigins":["http://localhost"]}});
        let data = self.query("T3CreateEasSimulatorSession", vars).await?;
        Ok(required(&data["deviceRunSession"]["createDeviceRunSession"], "id")?.to_owned())
    }
    pub async fn active(&self, row: &Value) -> Result<Option<String>> {
        let data=self.query("T3ActiveEasSimulatorSessions",json!({"appId":row["appId"],"filter":{"statuses":["NEW","QUEUED","STARTING","IN_PROGRESS"]}})).await?;
        let edges = data["app"]["byId"]["deviceRunSessionsPaginated"]["edges"]
            .as_array()
            .context("Expo sessions unavailable")?;
        Ok(edges
            .iter()
            .map(|e| &e["node"])
            .find(|v| v["name"] == row["name"])
            .and_then(|v| v["id"].as_str())
            .map(str::to_owned))
    }
    pub async fn stop(&self, id: &str) -> Result<()> {
        let info = self
            .query("T3StopEasSimulatorSession", json!({"id":id}))
            .await?;
        let session = &info["deviceRunSession"]["ensureDeviceRunSessionStopped"];
        ensure!(
            session["id"] == id && matches!(s(session, "status"), "STOPPED" | "ERRORED"),
            "Waiting for Expo to confirm the simulator has stopped"
        );
        Ok(())
    }
    pub async fn status(&self, id: &str) -> Result<Value> {
        let mut info = self
            .query("T3EasSimulatorSession", json!({"id":id}))
            .await?;
        Ok(info["deviceRunSessions"]["byId"].take())
    }
    pub async fn connect(&self, session: &str, platform: &str, dir: &Path) -> Result<Preview> {
        for _ in 0..90 {
            let data = self.status(session).await?;
            ensure!(
                !matches!(s(&data, "status"), "STOPPED" | "ERRORED"),
                "Expo could not start this session"
            );
            let cfg = &data["remoteConfig"];
            if data["status"] == "IN_PROGRESS" && cfg.is_object() {
                let origin = endpoint(required(cfg, "previewApiUrl")?)?
                    .origin()
                    .ascii_serialization();
                let token = required(cfg, "webPreviewToken")?.to_string();
                let prefix = if platform == "ios" {
                    ""
                } else {
                    "/vendor/serve-emu"
                };
                let url = format!("{origin}{prefix}/api");
                if let Ok(info) = response(self.client.get(url).bearer_auth(&token)).await {
                    let device = required(
                        &info,
                        if platform == "ios" {
                            "device"
                        } else {
                            "serial"
                        },
                    )?
                    .to_string();
                    ensure!(machine::identifier(&device), "Invalid Expo device name");
                    let base = required(cfg, "agentDeviceRemoteSessionUrl")?;
                    endpoint(base)?;
                    lease::write_config(
                        dir,
                        base,
                        required(cfg, "agentDeviceRemoteSessionToken")?,
                    )?;
                    return Ok(Preview {
                        origin,
                        token,
                        device,
                    });
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        bail!("Expo boot timed out")
    }
}
pub(super) struct Preview {
    pub origin: String,
    pub token: String,
    pub device: String,
}

pub(super) async fn account(host: &Shared, cfg: &Value) -> Result<Value> {
    let api = Expo::new(host, cfg).await?;
    let data = api.query("T3ExpoViewer", json!({})).await?;
    let actor = &data["meActor"];
    let name = ["username", "firstName", "__typename"]
        .iter()
        .find_map(|k| actor[*k].as_str())
        .context("No Expo account is signed in")?;
    let apps = rows(actor, "accounts")
        .iter()
        .flat_map(|v| rows(&v["appsPaginated"], "edges"))
        .map(|v| &v["node"])
        .filter(|v| v["id"].is_string() && v["fullName"].is_string())
        .map(|v| json!({"id":v["id"],"fullName":v["fullName"]}))
        .collect::<Vec<_>>();
    Ok(json!({"signedInAs":name,"credentialSource":api.source,"apps":apps}))
}
pub(super) async fn catalog(host: &Shared, cfg: &Value) -> Result<Vec<Value>> {
    Expo::new(host, cfg).await?;
    Ok([("ios","iPhone (Expo Simulator)"),("android","Android (Expo Simulator)")].into_iter().map(|(platform,name)|{
        json!({"hostId":cfg["id"],"id":format!("eas-{platform}"),"platform":platform,"name":name,"version":"Cloud","booted":false,"physical":false})
    }).collect())
}
pub(super) fn app_id(cwd: &Path, config: &Value) -> Result<String> {
    let app = cwd.join("app.json");
    if !app.is_symlink()
        && app
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1_048_576)
        && let Ok(bytes) = fs::read(app)
        && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        && let Some(id) = value
            .pointer("/expo/extra/eas/projectId")
            .or_else(|| value.pointer("/extra/eas/projectId"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
    {
        return Ok(id.to_string());
    }
    Ok(required(config, "appId")
        .context(
            "Choose an Expo project in device settings or set extra.eas.projectId in app.json",
        )?
        .to_owned())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graphql_operations_are_self_contained() {
        let mut docs = DOCUMENTS.split("\n\n");
        assert_eq!(docs.clone().count(), 5);
        assert!(docs.all(|doc| {
            doc.trim_end().ends_with('}')
                && doc
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|name| name.starts_with("T3"))
        }));
    }
}
