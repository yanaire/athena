//! Only an explicit prepare request may fetch and install a distribution.
//! Browsing the catalog never executes an agent or a package manager.
use super::*;
use crate::archive;
use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};
use url::Url;

const INDEX: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const CDN: &str = "cdn.agentclientprotocol.com";

pub(super) fn agent_id(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && !id.ends_with('.')
}

fn version(v: &str) -> bool {
    v.len() <= 128
        && v.starts_with(|c: char| c.is_ascii_alphanumeric())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn link(value: &Value, icon: bool) -> Option<&str> {
    let raw = value.as_str()?;
    let url = Url::parse(raw).ok()?;
    (raw.len() <= 2048
        && url.scheme() == "https"
        && url.password().is_none()
        && url.username().is_empty()
        && (!icon || url.host_str() == Some(CDN) && url.port().is_none()))
    .then_some(raw)
}

fn target() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = std::env::consts::ARCH;
    let suffix = if cfg!(target_env = "musl") {
        "-musl"
    } else {
        ""
    };
    format!("{os}-{arch}{suffix}")
}

fn pinned(kind: &str, spec: &str) -> bool {
    static PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:@[a-z0-9._-]+/)?[a-z0-9][a-z0-9._-]*@v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9a-z.-]+)?(?:\+[0-9a-z.-]+)?$").unwrap()
    });
    static PY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^[a-z0-9][a-z0-9._-]*(?:@|==)v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9a-z.-]+)?(?:\+[0-9a-z.-]+)?$").unwrap()
    });
    spec.len() <= 256
        && match kind {
            "npx" => PACKAGE.is_match(spec),
            "uvx" => PY.is_match(spec),
            _ => false,
        }
}

fn command(raw: &str) -> Option<String> {
    let name = raw.trim().replace('\\', "/");
    let name = name.strip_prefix("./").unwrap_or(&name);
    if name.ends_with('/') || name.len() > 1024 {
        return None;
    }
    archive::relative(name).ok().map(str::to_owned)
}

fn distribution(kind: &str, d: &Value) -> Option<Value> {
    let mut d = d.clone();
    if !d.is_object() {
        return None;
    }
    if kind == "binary" {
        link(&d["archive"], false)?;
        d["cmd"] = json!(command(d["cmd"].as_str()?)?);
        if let Some(sum) = d.get("sha256") {
            let sha = sum.as_str()?;
            if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
        }
    } else if !pinned(kind, d["package"].as_str()?) {
        return None;
    }
    if let Some(args) = d.get("args") {
        let args = args.as_array()?;
        if args.len() > 64
            || !args.iter().all(|a| {
                a.as_str()
                    .is_some_and(|s| s.len() <= 1024 && !s.contains('\0'))
            })
        {
            return None;
        }
    }
    if let Some(env) = d.get("env") {
        let env = env.as_object()?;
        if env.len() > 64
            || env.iter().any(|(name, value)| {
                !providers::valid_name(name)
                    || !value
                        .as_str()
                        .is_some_and(|s| s.len() <= 1024 && !s.contains('\0'))
            })
        {
            return None;
        }
    }
    Some(d)
}

pub(super) struct Agent {
    pub info: Value,
    pub dist: Value,
}
impl Agent {
    fn parse(row: &Value, platform: &str) -> Option<Self> {
        let id = row["id"].as_str()?;
        let name = row["name"].as_str()?.trim();
        let release = row["version"].as_str()?;
        let description = row["description"].as_str()?;
        if !agent_id(id)
            || !version(release)
            || name.is_empty()
            || name.chars().count() > 160
            || description.chars().count() > 1024
        {
            return None;
        }
        let authors = row.get("authors").cloned().unwrap_or_else(|| json!([]));
        if authors.as_array()?.len() > 16
            || authors
                .as_array()?
                .iter()
                .any(|v| !v.as_str().is_some_and(|s| s.chars().count() <= 256))
        {
            return None;
        }
        let candidates = &row["distribution"];
        let (kind, dist) = ["binary", "npx", "uvx"].into_iter().find_map(|kind| {
            let d = &candidates[kind];
            let d = if kind == "binary" {
                d.get(platform)
                    .or_else(|| (platform == "windows-aarch64").then(|| &d["windows-x86_64"]))?
            } else {
                d
            };
            Some((kind, distribution(kind, d)?))
        })?;
        Some(Self {
            info: json!({"id":id,"name":name,"version":release,"description":description,"authors":authors,
            "license":row["license"].as_str().filter(|s|s.chars().count()<=128),"website":link(&row["website"],false),
            "repository":link(&row["repository"],false),"icon":link(&row["icon"],true),"distribution":kind,
            "integrity":if dist["sha256"].is_string(){"sha256"}else{"registry"}}),
            dist,
        })
    }

    fn rank(&self, q: &str) -> Option<u8> {
        if q.is_empty() {
            return Some(100);
        }
        let id = self.info["id"].as_str()?.to_lowercase();
        let name = self.info["name"].as_str()?.to_lowercase();
        if id == q || name == q {
            return Some(0);
        }
        if id.starts_with(q) || name.starts_with(q) {
            return Some(10);
        }
        let terms = q.split_whitespace();
        let key = format!("{id} {name}");
        let tokens = key.split(|c: char| !c.is_ascii_alphanumeric());
        if terms
            .clone()
            .all(|t| tokens.clone().any(|word| word.starts_with(t)))
        {
            return Some(20);
        }
        if terms.clone().all(|t| key.contains(t)) {
            return Some(30);
        }
        let authors = self.info["authors"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if terms.clone().all(|t| authors.contains(t)) {
            return Some(40);
        }
        let all = format!(
            "{key} {authors} {}",
            self.info["description"].as_str()?.to_lowercase()
        );
        q.split_whitespace().all(|t| all.contains(t)).then_some(50)
    }
}

fn parse(index: &Value) -> Result<Vec<Agent>> {
    ensure!(
        index["version"].as_str().is_some_and(version),
        "Invalid registry version"
    );
    let entries = index["agents"].as_array().context("Catalog missing")?;
    ensure!(entries.len() <= 512, "Agent catalog too large");
    let target = target();
    let mut seen = HashSet::new();
    Ok(entries
        .iter()
        .filter_map(|v| Agent::parse(v, &target))
        .filter(|a| seen.insert(a.info["id"].clone()))
        .collect())
}

async fn load(host: &Host, refresh: bool) -> Result<Vec<Agent>> {
    let now = chrono::Utc::now().timestamp();
    if !refresh
        && let Some(data) = host.database.record("acp-index", "registry")?
        && data["fetched"]
            .as_i64()
            .is_some_and(|s| s <= now && s > now - 300)
        && let Ok(rows) = parse(&data["index"])
    {
        return Ok(rows);
    }
    let body = archive::metadata(&archive::http()?, INDEX).await?;
    ensure!(body.len() <= 1024 * 1024, "Agent catalog too large");
    let index: Value = serde_json::from_str(&body)?;
    let rows = parse(&index)?;
    host.database.put(
        "acp-index",
        "registry",
        &json!({"fetched":now,"index":index}),
    )?;
    Ok(rows)
}
pub(super) async fn find(host: &Host, id: &str) -> Result<Agent> {
    load(host, true)
        .await
        .context(Failure("registry_unavailable"))?
        .into_iter()
        .find(|v| v.info["id"] == id)
        .context(Failure("agent_not_found"))
}

fn ranked(entries: Vec<Agent>, query: &str, limit: usize) -> Vec<Value> {
    let q = query.trim().to_lowercase();
    let mut scores = entries
        .into_iter()
        .filter_map(|a| {
            Some((
                a.rank(&q)?,
                a.info["name"].as_str()?.to_lowercase(),
                a.info["id"].as_str()?.to_owned(),
                a.info,
            ))
        })
        .collect::<Vec<_>>();
    scores.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    scores.into_iter().take(limit).map(|a| a.3).collect()
}

pub(super) async fn search(host: &Host, input: &Value) -> Result<Value> {
    let q = input["query"].as_str().unwrap_or("");
    let limit = input["limit"].as_u64().unwrap_or(20);
    ensure!(
        q.chars().count() <= 120 && (1..=512).contains(&limit),
        "Invalid search"
    );
    let entries = load(host, false)
        .await
        .context(Failure("registry_unavailable"))?;
    Ok(json!({"agents":ranked(entries,q,limit as usize)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runner_arguments_are_exact() {
        assert!(pinned("npx", "@example/tool@1.3.2-prerelease.12"));
        assert!(pinned("uvx", "tool==1.2.3"));
        for raw in [
            "a@latest",
            "../tool@1.2.3",
            "--verbose@1.1.1",
            "file:tool@1.2.3",
            "x@1.2.3\n",
            "a@^1.2.3",
            "@a/../b@1.2.3",
        ] {
            assert!(!pinned("npx", raw), "{raw}");
        }
        assert!(command("./bin/tool").is_some());
        assert!(command("bin/../tool").is_none());
        assert!(!agent_id("../target"));
    }
    #[test]
    fn search_prioritizes_names_and_filters_distributions() {
        let make = |id: &str| {
            json!({"id":id,"name":id,"version":"v1","description":"hello","authors":["Hello World"],
            "icon":"https://example.com/user.svg","distribution":{"npx":{"package":"@test/agent@1.0.2"}}})
        };
        let mut binary = make("hello");
        binary["distribution"]["binary"][target()] =
            json!({"archive":"https://example.com/x","cmd":"./bin/agent","sha256":"f".repeat(64)});
        let mut bad = make("bad");
        bad["distribution"]["npx"]["package"] = json!("latest");
        let raw = json!({"version":"1.0.0","agents":[make("world"),make("say-hello"),binary,make("hello-acp"),bad,make("hello")]});
        let agents = ranked(parse(&raw).unwrap(), "hELlo", 100);
        assert_eq!(
            agents
                .iter()
                .map(|v| v["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["hello", "hello-acp", "say-hello", "world"]
        );
        assert_eq!(agents[0]["distribution"], "binary");
        assert_eq!(agents[0]["integrity"], "sha256");
        assert!(agents[0]["icon"].is_null());
    }
}
