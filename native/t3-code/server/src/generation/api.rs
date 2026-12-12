//! Environment text-only endpoints are independent of conversational agents.
use super::*;
use crate::{db::records, vault};
use reqwest::blocking::{Client, RequestBuilder};
use rusqlite::Connection;
use serde_json::json;
use std::{collections::BTreeMap, io::Read, time::Duration};
const HIDDEN: &str = "••••••";
const CATALOG: &str = "text-generator-models";

fn slot(id: &str) -> String {
    format!("generator:{}", crate::digest(id))
}
fn validate(v: &Value) -> Result<()> {
    ensure!(
        matches!(v["kind"].as_str(), Some("anthropic" | "openaiCompatible")),
        "Invalid text API type"
    );
    let raw = required(v, "baseUrl")?;
    let base = url::Url::parse(raw).map_err(|_| anyhow::anyhow!("Invalid text API address"))?;
    ensure!(
        raw.len() <= 2048
            && base.host().is_some()
            && matches!(base.scheme(), "http" | "https")
            && base.username().is_empty()
            && base.password().is_none()
            && base.fragment().is_none()
            && base.query().is_none(),
        "Invalid text API address"
    );
    if v["apiKey"].is_object() || v["apiKey"].as_str().is_some_and(|s| !s.is_empty()) {
        crate::mcp::settings::address(raw)?;
    }
    Ok(())
}
fn same_endpoint(old: &Value, new: &Value) -> bool {
    old["kind"] == new["kind"] && old["baseUrl"] == new["baseUrl"]
}
pub(crate) fn protect(
    host: &Host,
    db: &Connection,
    before: &Value,
    settings: &mut Value,
) -> Result<()> {
    let previous = &before["textGenerators"];
    for (id, _) in previous.as_object().into_iter().flatten() {
        if settings["textGenerators"].get(id).is_none() {
            vault::remove(db, &slot(id))?;
            records::delete(db, CATALOG, id)?;
        }
    }
    let instances = settings["providerInstances"].clone();
    for (id, v) in settings
        .get_mut("textGenerators")
        .and_then(Value::as_object_mut)
        .into_iter()
        .flatten()
    {
        ensure!(
            !providers::built_in(id)
                && instances.get(id).is_none()
                && !id.starts_with('-')
                && id.len() <= 128,
            "Text API ID already in use"
        );
        validate(v)?;
        if v.get("enabled").is_none() {
            v["enabled"] = json!(true);
        }
        let old = &previous[id];
        let replacement = v["apiKey"].as_str().is_some_and(|key| key != HIDDEN);
        match v.get("apiKey") {
            Some(Value::String(key)) if key == HIDDEN => {
                ensure!(
                    old["apiKey"] == HIDDEN && same_endpoint(old, v),
                    "Enter the API key for the new endpoint"
                );
            }
            Some(Value::String(key)) if !key.is_empty() => {
                ensure!(
                    key.len() <= 32768 && !key.contains(['\r', '\n', '\0']),
                    "Invalid API key"
                );
                vault::set(host, db, &slot(id), key)?;
                v["apiKey"] = json!(HIDDEN);
            }
            Some(Value::Object(_)) => {
                let source = &v["apiKey"];
                required(source, "provider")?;
                required(source, "reference")?;
                vault::remove(db, &slot(id))?;
            }
            None | Some(Value::Null | Value::String(_)) => {
                vault::remove(db, &slot(id))?;
                v["apiKey"] = json!("");
            }
            _ => bail!("Invalid API key"),
        }
        if old != v || replacement {
            records::delete(db, CATALOG, id)?;
        }
    }
    Ok(())
}
pub(super) struct Api {
    client: Client,
    base: String,
    key: String,
    anthropic: bool,
}
impl Api {
    pub(super) fn new(host: &Host, id: &str, v: &Value, stored: &Value) -> Result<Self> {
        crate::policy::check_generators()?;
        validate(v)?;
        let key = match v.get("apiKey") {
            Some(Value::String(secret)) if secret == HIDDEN => {
                ensure!(
                    same_endpoint(v, stored) && stored["apiKey"] == HIDDEN,
                    "Key belongs to another endpoint"
                );
                host.database
                    .read(|db| vault::get(host, db, &slot(id))?.context("Missing API key"))?
            }
            Some(source @ Value::Object(_)) => crate::secrets::source::resolve(host, source)?,
            _ => v["apiKey"].as_str().unwrap_or_default().to_string(),
        };
        ensure!(!key.contains(['\0', '\r', '\n']), "Invalid API key");
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(75))
            .connect_timeout(Duration::from_secs(8))
            .build()?;
        Ok(Self {
            client,
            key,
            anthropic: v["kind"] == "anthropic",
            base: required(v, "baseUrl")?.trim_end_matches('/').into(),
        })
    }
    fn request(&self, mut req: RequestBuilder) -> Result<Value> {
        if self.anthropic {
            req = req
                .header("anthropic-version", "2023-06-01")
                .header("x-api-key", &self.key);
        } else if !self.key.is_empty() {
            req = req.bearer_auth(&self.key);
        }
        let response = req
            .send()
            .map_err(|_| anyhow::anyhow!("Text API connection failed"))?;
        ensure!(
            response.status().is_success(),
            "Text API returned HTTP {}",
            response.status().as_u16()
        );
        let mut body = Vec::new();
        response
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut body)
            .context("Unable to read text API response")?;
        ensure!(body.len() <= 4 * 1024 * 1024, "Text API response too large");
        serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("Expected a JSON response"))
    }
    pub(super) fn generate(&self, model: &str, prompt: &str) -> Result<String> {
        let mut request = json!({"model":model,"messages":[{"role":"user","content":prompt}]});
        let path = if self.anthropic {
            request["max_tokens"] = json!(4096);
            "messages"
        } else {
            "chat/completions"
        };
        let result = self.request(
            self.client
                .post(format!("{}/{path}", self.base))
                .json(&request),
        )?;
        let content = if self.anthropic {
            &result["content"]
        } else {
            &result["choices"][0]["message"]["content"]
        };
        let output = if let Some(s) = content.as_str() {
            s.to_owned()
        } else {
            content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let value = clean(&output);
        ensure!(
            !value.is_empty() && value.len() <= 1024 * 1024,
            "No usable text API response"
        );
        Ok(value.to_owned())
    }
    fn models(&self) -> Result<Vec<Value>> {
        let mut models = BTreeMap::new();
        let mut cursor = None;
        for _ in 0..20 {
            let mut req = self.client.get(format!("{}/models", self.base));
            if self.anthropic {
                req = req.query(&[("limit", "100")]);
                if let Some(c) = &cursor {
                    req = req.query(&[("after_id", c)]);
                }
            }
            let page = self.request(req)?;
            for item in page["data"].as_array().context("Expected models list")? {
                let Some(key) = item["id"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 512)
                else {
                    continue;
                };
                let name = item["display_name"]
                    .as_str()
                    .or(item["name"].as_str())
                    .filter(|s| !s.is_empty() && s.len() <= 512)
                    .unwrap_or(key);
                if models.len() < 5000 {
                    models.insert(key.to_owned(), json!({"id":key,"name":name}));
                }
            }
            if !self.anthropic || page["has_more"] != true {
                break;
            }
            let last = required(&page, "last_id")?.to_owned();
            if cursor.as_ref() == Some(&last) {
                break;
            }
            cursor = Some(last);
        }
        Ok(models.into_values().collect())
    }
}

impl Host {
    pub(crate) fn list_generators(&self, input: &Value) -> Result<Value> {
        let key = required(input, "id")?;
        let settings = self.database.settings()?;
        let stored = &settings["textGenerators"][key];
        let explicit = input["config"].is_object();
        let config = if explicit { &input["config"] } else { stored };
        let test = input["test"] == true;
        if !explicit
            && !test
            && input["refresh"] != true
            && let Some(rows) = self.database.record(CATALOG, key)?
        {
            return Ok(rows);
        }
        let api = Api::new(self, key, config, stored)?;
        let models = api.models()?;
        let mut result = json!({"models":models});
        if test {
            let candidate = models
                .iter()
                .find(|v| {
                    ["haiku", "mini", "flash", "nano"]
                        .iter()
                        .any(|part| v["id"].as_str().unwrap_or("").to_lowercase().contains(part))
                })
                .or(models.first());
            let model = input["model"]
                .as_str()
                .or_else(|| candidate?["id"].as_str())
                .context("Select a model to test")?;
            api.generate(model, "Reply with OK.")?;
            result["testedModel"] = json!(model);
        } else if !explicit {
            self.database.edit_records(|db| {
                if providers::stored(db)?["textGenerators"][key] == *config {
                    records::put(db, CATALOG, key, &result)?;
                }
                Ok(())
            })?;
        }
        Ok(result)
    }
}
