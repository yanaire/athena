use super::*;
use std::path::Path;
use url::Url;

pub(super) struct Codex {
    stream: Process,
    completed: Vec<Value>,
    seq: u64,
}
impl Codex {
    pub(super) async fn open(profile: &Value, cwd: &Path) -> Result<Self> {
        Self::initialize(Self::launch(profile, cwd, &[])?).await
    }
    pub(super) fn launch(profile: &Value, cwd: &Path, extra: &[String]) -> Result<Process> {
        let mut args = vec!["app-server", "--listen", "stdio://"];
        args.extend(extra.iter().map(String::as_str));
        Process::launch("codex", profile, cwd, "codex", &args)
    }
    pub(super) async fn initialize(stream: Process) -> Result<Self> {
        let mut this = Self {
            stream,
            seq: 0,
            completed: vec![],
        };
        this.rpc("initialize",json!({"clientInfo":{"name":"t3code","title":"T3 Code","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}})).await?;
        this.stream.send(json!({"method":"initialized"})).await?;
        Ok(this)
    }
    async fn read(&mut self) -> Result<Value> {
        let frame = self.stream.next().await?;
        if frame["method"].is_string() {
            if !frame["id"].is_null() {
                self.stream.send(json!({"id":frame["id"],"error":{"code":-32601,"message":"Unsupported during setup"}})).await?;
            } else if frame["method"] == "account/login/completed" {
                ensure!(self.completed.len() < 32, "Too many sign-in responses");
                self.completed.push(frame["params"].clone());
            }
        }
        Ok(frame)
    }
    pub(super) async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        self.stream
            .send(json!({"id":self.seq,"method":method,"params":params}))
            .await?;
        tokio::time::timeout(Duration::from_secs(45), async {
            loop {
                let frame = self.read().await?;
                if frame["id"] == self.seq && frame["method"].is_null() {
                    ensure!(frame["error"].is_null(), "Provider rejected request");
                    return frame.get("result").cloned().context("Missing response");
                }
            }
        })
        .await?
    }
    async fn completion(&mut self, login: &str) -> Result<()> {
        loop {
            if let Some(msg) = self.completed.iter().find(|v| v["loginId"] == login) {
                ensure!(msg["success"] == true, "Login failed");
                return Ok(());
            }
            self.read().await?;
        }
    }
    pub(super) async fn done(self) {
        self.stream.done().await;
    }
    pub(super) async fn account(&mut self) -> Result<Value> {
        let result = self
            .rpc("account/read", json!({"refreshToken":false}))
            .await?;
        let account = &result["account"];
        if account.is_null() {
            return Ok(json!({"status":"unauthenticated"}));
        }
        Ok(identity_summary(
            account,
            "type",
            required(account, "type")?,
        ))
    }
}

fn identity_summary(account: &Value, kind: &str, default: &str) -> Value {
    let mut result = json!({"status":"authenticated","canLogout":true,"type":default});
    for (key, name) in [(kind, "type"), ("email", "email"), ("planType", "label")] {
        if let Some(text) = account[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 320 && !s.contains(char::is_control))
        {
            result[name] = json!(text);
        }
    }
    result
}

fn link(url: &str, claude: bool) -> Result<&str> {
    ensure!(
        url.len() <= 16384 && !url.contains(char::is_whitespace) && !url.contains(char::is_control),
        "Invalid sign-in link"
    );
    let parsed = Url::parse(url)?;
    ensure!(
        parsed.username().is_empty() && parsed.password().is_none(),
        "Invalid sign-in link"
    );
    let hostname = parsed.host_str().context("Missing login host")?;
    ensure!(
        parsed.scheme() == "https"
            || parsed.scheme() == "http" && matches!(hostname, "127.0.0.1" | "localhost" | "[::1]"),
        "Not a secure web address"
    );
    if claude {
        ensure!(
            ["claude.ai", "claude.com", "anthropic.com"]
                .iter()
                .any(|h| hostname == *h || hostname.ends_with(&format!(".{h}"))),
            "Invalid Claude login host"
        );
    }
    Ok(url)
}

pub(super) async fn codex(job: &mut Job, host: &Host, cwd: &Path) -> Result<Value> {
    let submitted = if job.method == "apiKey" {
        job.wait(host,json!({"type":"credentials","id":"apiKey","fields":[{"name":"apiKey","label":"OpenAI API key","secret":true}]}))?;
        Some(job.answer().await?)
    } else {
        None
    };
    let mut api = Codex::open(&job.profile, cwd).await?;
    match job.method.as_str() {
        "logout" => {
            api.rpc("account/logout", Value::Null).await?;
        }
        "apiKey" => {
            let response = submitted.context("Missing sign-in details")?;
            let key = required(&response["values"], "apiKey")?.trim();
            let result = api
                .rpc("account/login/start", json!({"type":"apiKey","apiKey":key}))
                .await?;
            ensure!(result["type"] == "apiKey", "Unexpected response");
        }
        "chatgpt" => {
            let kind = if job.local {
                "chatgpt"
            } else {
                "chatgptDeviceCode"
            };
            let start = api.rpc("account/login/start", json!({"type":kind})).await?;
            let login = required(&start, "loginId")?;
            let interaction = match required(&start, "type")? {
                "chatgpt" => {
                    json!({"type":"browser","id":"browser","url":link(required(&start,"authUrl")?,false)?,"requiresConsent":false,"acceptsCallback":false})
                }
                "chatgptDeviceCode" => {
                    let code = required(&start, "userCode")?.trim();
                    ensure!(code.len() <= 256, "Invalid device code");
                    json!({"type":"deviceCode","id":"deviceCode","url":link(required(&start,"verificationUrl")?,false)?,"userCode":code})
                }
                _ => bail!("Invalid sign-in method"),
            };
            job.wait(host, interaction)?;
            tokio::select! {
                biased;
                _=job.stop.cancelled()=>{
                    let _=tokio::time::timeout(Duration::from_secs(2),api.rpc("account/login/cancel",json!({"loginId":login}))).await;
                    bail!("Cancelled");
                }
                result=api.completion(login)=>result?,
            }
        }
        _ => bail!("Unknown sign-in method"),
    }
    job.verifying(host)?;
    let account = api.account().await?;
    ensure!(
        (account["status"] == "authenticated") != (job.method == "logout"),
        "Account did not change"
    );
    api.stream.done().await;
    Ok(account)
}

pub(super) async fn claude(job: &mut Job, host: &Host, cwd: &Path) -> Result<Value> {
    let launch = |args: &[&str]| Process::launch("claudeAgent", &job.profile, cwd, "claude", args);
    if job.method == "logout" {
        launch(&["auth", "logout"])?.finish(65536).await?;
        return Ok(json!({"status":"unauthenticated"}));
    }
    ensure!(
        matches!(job.method.as_str(), "claudeai" | "console" | "sso"),
        "Unsupported sign-in method"
    );
    let mut process = launch(&["auth", "login", &format!("--{}", job.method)])?;
    let mut asked = false;
    let mut submitted = false;
    loop {
        tokio::select! {
            line=process.next_line(65536)=>{
                let Some(text)=line?else{break;};
                if !asked&&let Ok(url)=link(text.trim(),true){
                    job.wait(host,json!({"type":"browser","id":job.op,"url":url,"requiresConsent":false,"acceptsCallback":true}))?;
                    asked=true;
                }
            }
            Some(answer)=job.receive.recv(),if asked&&!submitted=>{
                let code=required(&answer,"callback")?;
                process.raw(format!("{code}\n").as_bytes()).await?;
                submitted=true;
            }
        }
    }
    process.finish(65536).await?;
    job.verifying(host)?;
    let status = launch(&["auth", "status", "--json"])?
        .finish(256 * 1024)
        .await?;
    let account: Value = serde_json::from_slice(&status)?;
    ensure!(
        account["loggedIn"] == true,
        "Claude did not confirm sign-in"
    );
    Ok(identity_summary(&account, "authMethod", &job.method))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_links_are_web_urls_and_claude_links_require_exact_domains() {
        for input in [
            "javascript:alert(1)",
            "file:///secret",
            "http://claude.com",
            "https://fakeclaude.ai",
            "https://a.claude.com@fake.com",
            "https://example.com/claude.ai",
            "https://bad@claude.ai",
            "https://claude.ai/\nmore",
        ] {
            assert!(link(input, true).is_err(), "{input}");
        }
        assert!(link("https://accounts.claude.com/login", true).is_ok());
        assert!(link("https://auth.openai.com/x", false).is_ok());
    }
}
