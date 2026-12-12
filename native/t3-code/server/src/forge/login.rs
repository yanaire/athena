//! Device authorization is opt-in per build. A fork must supply its own
//! public application ID. Client secrets are never required by this flow.
use super::client::{self, Api, Remote, secret_name};
use super::*;
use chrono::Utc;

#[derive(Clone)]
pub(super) struct SignIn {
    code: String,
    expires: i64,
    interval: u64,
    stop: CancellationToken,
}

pub fn client_id() -> Option<String> {
    std::env::var("T3CODE_GITHUB_APP_CLIENT_ID")
        .ok()
        .filter(|s| !s.trim().is_empty())
}
fn post(path: &str, input: &Value) -> Result<Value> {
    let response = client::http()?
        .post(format!("https://github.com/login/{path}"))
        .header("Accept", "application/json")
        .json(input)
        .send()
        .map_err(|_| anyhow!("Cannot reach GitHub sign-in"))?;
    client::decode(&client::content(response, "GitHub sign-in")?)
}
impl Host {
    pub(super) fn sign_in(&self, method: &str, input: &Value) -> Result<Value> {
        let host = required(input, "host")?;
        let kind = required(input, "provider")?;
        ensure!(
            kind == "github" && host == "github.com",
            "App sign-in is unavailable for this host"
        );
        let client_id = client_id()
            .context("Configure T3CODE_GITHUB_APP_CLIENT_ID for GitHub device sign-in")?;
        let sign_ins = || {
            self.forge
                .signins
                .lock()
                .map_err(|_| anyhow!("Sign-in state unavailable"))
        };
        match method {
            "sourceControl.signInStart" => {
                let response = post("device/code", &json!({"client_id":client_id}))?;
                let verify = required(&response, "verification_uri")?;
                ensure!(
                    verify.starts_with("https://github.com/"),
                    "Unexpected sign-in origin"
                );
                let expires = Utc::now().timestamp_millis()
                    + response["expires_in"]
                        .as_i64()
                        .context("Missing expiry")?
                        .clamp(1, 3600)
                        * 1000;
                let request = SignIn {
                    code: required(&response, "device_code")?.to_owned(),
                    expires,
                    interval: response["interval"].as_u64().unwrap_or(5).clamp(1, 60),
                    stop: self.shutdown.child_token(),
                };
                let reply = json!({"userCode":required(&response,"user_code")?,"verificationUri":verify,"expiresAt":expires});
                if let Some(old) = sign_ins()?.insert(host.into(), request) {
                    old.stop.cancel();
                }
                Ok(reply)
            }
            "sourceControl.signInCancel" => {
                if let Some(entry) = sign_ins()?.remove(host) {
                    entry.stop.cancel();
                }
                Ok(Value::Null)
            }
            _ => {
                let mut request = sign_ins()?
                    .get(host)
                    .cloned()
                    .context("Start sign-in first")?;
                loop {
                    for _ in 0..request.interval * 5 {
                        ensure!(!request.stop.is_cancelled(), "Sign-in cancelled");
                        ensure!(
                            Utc::now().timestamp_millis() < request.expires,
                            "Sign-in expired"
                        );
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    let response = post(
                        "oauth/access_token",
                        &json!({"client_id":client_id,"device_code":request.code,
                        "grant_type":"urn:ietf:params:oauth:grant-type:device_code"}),
                    )?;
                    match response["error"].as_str() {
                        Some("authorization_pending") => continue,
                        Some("slow_down") => {
                            request.interval = (request.interval + 5).min(120);
                            continue;
                        }
                        Some("access_denied") => bail!("Sign-in denied"),
                        Some("expired_token") => bail!("Sign-in expired"),
                        Some(_) => bail!("GitHub declined sign-in"),
                        None => {}
                    }
                    let token = required(&response, "access_token")?;
                    let api = Api {
                        remote: Remote::standard(kind, "user/account", Some(host))?,
                        cwd: self.roots.project.clone(),
                        token: Some(token.to_owned()),
                    };
                    let user = api.get("user")?;
                    let account = required(&user, "login")?;
                    let mut current = sign_ins()?;
                    ensure!(
                        !request.stop.is_cancelled()
                            && current.get(host).is_some_and(|v| v.code == request.code),
                        "Sign-in cancelled"
                    );
                    self.database.edit_records(|db|{
                        vault::set(self,db,&secret_name(kind,host),token)?;
                        if let Some(refresh)=response["refresh_token"].as_str(){vault::set(self,db,&format!("source-refresh:{host}"),refresh)?;}
                        let expires=response["expires_in"].as_i64().map(|s|Utc::now().timestamp()+s);
                        records::put(db,"forge-accounts",host,&json!({"account":account,"id":user["id"],"host":host,"provider":kind,"expires":expires}))
                    })?;
                    current.remove(host);
                    request.stop.cancel();
                    return Ok(json!({"account":account}));
                }
            }
        }
    }
}
