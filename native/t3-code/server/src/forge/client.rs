use super::*;
use reqwest::{Method, blocking::Client};
use std::io::Read;
use url::Url;
pub const LIMIT: usize = 16 * 1024 * 1024;
const PROVIDERS: &[(&str, &str)] = &[
    ("github", "github.com"),
    ("gitlab", "gitlab.com"),
    ("bitbucket", "bitbucket.org"),
    ("azure-devops", "dev.azure.com"),
    ("forgejo", "codeberg.org"),
    ("gitcafe", "git.cafe"),
    ("cursor-origin", "origin.cursor.com"),
    ("tanstack-source", "source.tanstack.com"),
];

pub fn default_host(provider: &str) -> Result<&'static str> {
    PROVIDERS
        .iter()
        .find(|(key, _)| *key == provider)
        .map(|(_, name)| *name)
        .context("Unknown source control provider")
}
pub fn provider(host: &str) -> Option<&'static str> {
    PROVIDERS
        .iter()
        .find(|(_, name)| *name == host)
        .map(|(key, _)| *key)
}
pub fn validate_host(host: &str) -> Result<()> {
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|part| !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "Invalid repository host"
    );
    Ok(())
}
pub fn validate_repo(repo: &str) -> Result<()> {
    let parts = repo.split('/').collect::<Vec<_>>();
    ensure!(
        repo.len() <= 512
            && (2..=16).contains(&parts.len())
            && parts.iter().all(|p| !matches!(*p, "" | "." | "..")
                && !p.starts_with('-')
                && p.bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))),
        "Use an owner and repository name"
    );
    Ok(())
}
pub fn escape(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}
pub fn secret_name(provider: &str, host: &str) -> String {
    format!("source-control:{provider}:{host}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub provider: String,
    pub host: String,
    pub repo: String,
}
impl Remote {
    pub fn parse(remote: &str) -> Result<Self> {
        ensure!(
            remote.len() <= 4000 && !remote.chars().any(|c| c.is_control() || c.is_whitespace()),
            "Invalid repository address"
        );
        let (host, path) = if let Some(value) = remote.strip_prefix("git@") {
            let (domain, path) = value.split_once(':').context("Invalid SSH repository")?;
            (domain.to_lowercase(), path.to_owned())
        } else {
            let url = Url::parse(remote).context("Use an HTTPS or SSH repository address")?;
            ensure!(
                matches!(url.scheme(), "https" | "ssh")
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && (url.username().is_empty()
                        || url.scheme() == "ssh" && url.username() == "git"),
                "Repository addresses cannot include passwords, access tokens or query parameters"
            );
            (
                url.host_str()
                    .context("Missing repository host")?
                    .to_lowercase(),
                url.path().trim_start_matches('/').to_owned(),
            )
        };
        let repo = path
            .trim_end_matches('/')
            .strip_suffix(".git")
            .unwrap_or(path.trim_end_matches('/'))
            .to_owned();
        validate_host(&host)?;
        validate_repo(&repo)?;
        let provider = provider(&host)
            .unwrap_or_else(|| {
                if host.contains("gitlab") {
                    "gitlab"
                } else if host.contains("github") {
                    "github"
                } else {
                    "forgejo"
                }
            })
            .into();
        Ok(Self {
            host,
            repo,
            provider,
        })
    }
    pub fn standard(kind: &str, repo: &str, host: Option<&str>) -> Result<Self> {
        let default = default_host(kind)?;
        let host = host.filter(|h| !h.is_empty()).unwrap_or(default);
        validate_host(host)?;
        validate_repo(repo)?;
        ensure!(
            host == default,
            "Select a project with a matching remote for custom hosts"
        );
        Ok(Self {
            provider: kind.to_owned(),
            repo: repo.into(),
            host: host.into(),
        })
    }
    pub fn info(&self) -> Value {
        json!({"provider":self.provider,"nameWithOwner":self.repo,
            "url":format!("https://{}/{}",self.host,self.repo),
            "sshUrl":format!("git@{}:{}.git",self.host,self.repo)})
    }
    pub fn api(&self, path: &str) -> String {
        let suffix = path.trim_start_matches('/');
        let repo = &self.repo;
        let base = match self.provider.as_str() {
            "gitlab" => format!("projects/{}", escape(repo)),
            "bitbucket" => format!("repositories/{repo}"),
            _ => format!("repos/{repo}"),
        };
        if suffix.is_empty() {
            base
        } else {
            format!("{base}/{suffix}")
        }
    }
    pub fn base(&self) -> Result<String> {
        Ok(match (self.provider.as_str(), self.host.as_str()) {
            ("github", "github.com") => "https://api.github.com".into(),
            ("github", host) => format!("https://{host}/api/v3"),
            ("gitlab", host) => format!("https://{host}/api/v4"),
            ("forgejo", host) => format!("https://{host}/api/v1"),
            ("bitbucket", "bitbucket.org") => "https://api.bitbucket.org/2.0".into(),
            ("azure-devops", "dev.azure.com") => "https://dev.azure.com".into(),
            _ => bail!("No REST endpoint configured for this source control provider"),
        })
    }
}

pub fn http() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(35))
        .connect_timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("T3Code-Rust/0.1")
        .build()?)
}

pub fn content(response: reqwest::blocking::Response, what: &str) -> Result<Vec<u8>> {
    bounded_content(response, what, LIMIT)
}
fn bounded_content(
    response: reqwest::blocking::Response,
    what: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    let status = response.status();
    ensure!(
        status.is_success(),
        "{what} returned HTTP {}",
        status.as_u16()
    );
    let mut bytes = Vec::new();
    response.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "{what} response too large");
    Ok(bytes)
}
pub fn decode(bytes: &[u8]) -> Result<Value> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(bytes).context("Unexpected repository response")
}

pub struct Api {
    pub remote: Remote,
    pub cwd: PathBuf,
    pub token: Option<String>,
}
impl Api {
    pub fn new(host: &Host, cwd: &Path, remote: Remote) -> Result<Self> {
        let token = host
            .database
            .read(|db| vault::get(host, db, &secret_name(&remote.provider, &remote.host)))?;
        Ok(Self {
            cwd: cwd.into(),
            remote,
            token,
        })
    }
    pub fn raw(&self, method: &str, path: &str, input: Option<&Value>) -> Result<Vec<u8>> {
        self.read_api(method, path, input, None, LIMIT)
    }
    pub fn patch(&self, path: &str, limit: usize) -> Result<Vec<u8>> {
        let accept = (self.remote.provider == "github").then_some("application/vnd.github.diff");
        self.read_api("GET", &self.remote.api(path), None, accept, limit)
    }
    fn read_api(
        &self,
        method: &str,
        path: &str,
        input: Option<&Value>,
        accept: Option<&str>,
        limit: usize,
    ) -> Result<Vec<u8>> {
        ensure!(
            !path.is_empty()
                && !path.starts_with(['-', '/'])
                && !path.contains("://")
                && !path.contains(['\r', '\n', '\0', '#'])
                && !path.split('/').any(|p| matches!(p, ".." | ".")),
            "Invalid repository API path"
        );
        let remote = &self.remote;
        if self.token.is_none() && matches!(remote.provider.as_str(), "github" | "gitlab") {
            let binary = if remote.provider == "gitlab" {
                "glab"
            } else {
                "gh"
            };
            if let Some(bin) = config::executable(binary) {
                let mut cmd = Command::new(bin);
                cmd.current_dir(&self.cwd)
                    .args(["api", "--hostname", &remote.host, "--method", method])
                    .env("GH_PROMPT_DISABLED", "1")
                    .env("GH_NO_UPDATE_NOTIFIER", "1")
                    .env("NO_COLOR", "1")
                    .env("GH_PAGER", "cat");
                if let Some(value) = accept {
                    cmd.args(["--header", &format!("Accept: {value}")]);
                }
                if input.is_some() {
                    cmd.args(["--input", "-"]);
                }
                // gh treats braces as expansion tokens; all variable URL components are encoded first.
                cmd.arg(path);
                let data = input
                    .map(serde_json::to_vec)
                    .transpose()?
                    .unwrap_or_default();
                return process::output(&mut cmd, &data, &[0], 45, limit, "Repository API");
            }
        }
        let base = remote.base()?;
        let mut request = http()?.request(
            Method::from_bytes(method.as_bytes())?,
            format!("{base}/{path}"),
        );
        if let Some(value) = accept {
            request = request.header("accept", value);
        }
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = input {
            request = request.json(body);
        }
        let response = request
            .send()
            .map_err(|_| anyhow!("Cannot reach the repository API"))?;
        bounded_content(response, "Repository API", limit)
    }
    pub fn request(&self, method: &str, path: &str, input: Option<&Value>) -> Result<Value> {
        decode(&self.raw(method, path, input)?)
    }
    pub fn get(&self, path: &str) -> Result<Value> {
        self.request("GET", path, None)
    }
    pub fn repo(&self, path: &str) -> Result<Value> {
        self.get(&self.remote.api(path))
    }
    pub fn change(&self, method: &str, path: &str, body: &Value) -> Result<Value> {
        self.request(method, &self.remote.api(path), Some(body))
    }
    pub fn graphql(&self, query: &str, vars: Value) -> Result<Value> {
        ensure!(
            self.remote.provider == "github",
            "This operation requires the GitHub GraphQL API"
        );
        let body = json!({"query":query,"variables":vars});
        let result = self.request("POST", "graphql", Some(&body))?;
        ensure!(
            result["errors"].is_null() && result["data"].is_object(),
            "GitHub declined this operation. Check repository access and refresh."
        );
        Ok(result["data"].clone())
    }
}

impl Api {
    /// A private GitHub Actions log may be a redirect to a signed asset.
    /// Do not forward the forge credential or expose the signed URL.
    pub(super) fn log(&self, path: &str) -> Result<Vec<u8>> {
        let route = self.remote.api(path);
        if self.remote.provider != "github" || self.token.is_none() {
            return self.raw("GET", &route, None);
        }
        let client = http()?;
        let response = client
            .get(format!("{}/{}", self.remote.base()?, route))
            .bearer_auth(self.token.as_ref().unwrap())
            .send()
            .map_err(|_| anyhow!("Log request failed"))?;
        if !response.status().is_redirection() {
            return content(response, "Repository log");
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|s| s.to_str().ok())
            .and_then(|url| Url::parse(url).ok())
            .context("Missing log URL")?;
        let host = location.host_str().context("Missing log host")?;
        ensure!(
            location.scheme() == "https"
                && location.port().is_none()
                && location.username().is_empty()
                && location.password().is_none()
                && (host == self.remote.host
                    || [
                        ".actions.githubusercontent.com",
                        ".blob.core.windows.net",
                        ".actions.github.com",
                        ".githubusercontent.com"
                    ]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))),
            "Unrecognized log storage"
        );
        let response = client
            .get(location)
            .send()
            .map_err(|_| anyhow!("Could not download the log"))?;
        content(response, "Log download")
    }
}
