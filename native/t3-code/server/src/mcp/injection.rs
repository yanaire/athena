use super::*;
use regex::{Captures, Regex};
use std::sync::LazyLock;
static ENV: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$\{(?:env:)?([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}").unwrap());

pub(super) fn expand(t: &mut Value) -> Result<bool> {
    let mut ok = true;
    let mut replace = |v: &mut Value| {
        if let Value::String(value) = v {
            *value = ENV
                .replace_all(value, |caps: &Captures| {
                    let name = &caps[1];
                    let found = if name.starts_with("T3CODE_") {
                        None
                    } else {
                        std::env::var(name).ok()
                    };
                    match (found, caps.get(2)) {
                        (value, Some(default)) if value.as_ref().is_none_or(String::is_empty) => {
                            default.as_str().to_owned()
                        }
                        (Some(value), _) => value,
                        _ => {
                            ok = false;
                            String::new()
                        }
                    }
                })
                .into_owned();
        }
    };
    let stdio = t["type"] == "stdio";
    if stdio {
        replace(&mut t["command"]);
        for arg in t["args"].as_array_mut().into_iter().flatten() {
            replace(arg);
        }
    } else {
        replace(&mut t["url"]);
        if let Some(oauth) = t.get_mut("oauth") {
            replace(&mut oauth["clientId"]);
            if let Some(secret) = oauth.get_mut("clientSecret") {
                replace(&mut secret["value"]);
            }
        }
    }
    for v in t[if stdio { "env" } else { "headers" }]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        replace(&mut v["value"]);
        ensure!(
            !s(v, "value").contains('\0') && (stdio || !s(v, "value").contains(['\n', '\r'])),
            "Invalid expanded value"
        );
    }
    if ok {
        if stdio {
            required(t, "command")?;
        } else {
            settings::address(required(t, "url")?)?;
        }
    }
    Ok(ok)
}
fn pairs(t: &Value, k: &str) -> Value {
    Value::Object(
        rows(t, k)
            .iter()
            .map(|v| (s(v, "name").to_string(), v["value"].clone()))
            .collect(),
    )
}
fn variables(t: &Value, k: &str) -> Vec<Value> {
    rows(t, k)
        .iter()
        .map(|v| json!({"name":v["name"],"value":v["value"]}))
        .collect()
}
impl SessionTools {
    pub fn codex(&self) -> Value {
        let mut cfg = json!({});
        for (key, t) in &self.servers {
            let spec = if t["type"] == "stdio" {
                json!({"command":t["command"],"args":t["args"],"env":pairs(t,"env")})
            } else {
                let mut server = json!({"url":t["url"],"http_headers":pairs(t,"headers")});
                if let Some(oauth) = t.get("oauth") {
                    server["oauth"] = json!({"client_id":oauth["clientId"]});
                    if let Some(secret) = oauth["clientSecret"]["value"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                    {
                        server["oauth"]["client_secret"] = json!(secret);
                    }
                }
                server
            };
            cfg[format!("mcp_servers.{key}")] = spec;
        }
        if !self.disabled.is_empty() {
            cfg["skills"] = json!({"config":self.disabled.iter().map(|name|json!({"name":name,"enabled":false})).collect::<Vec<_>>()});
        }
        cfg
    }
    pub fn claude(&self) -> Result<Option<tempfile::NamedTempFile>> {
        if self.servers.is_empty() {
            return Ok(None);
        }
        let mut doc = json!({"mcpServers":{}});
        for (key, t) in &self.servers {
            doc["mcpServers"][key] = if t["type"] == "stdio" {
                json!({"command":t["command"],"args":t["args"],"env":pairs(t,"env")})
            } else {
                json!({"type":"http","url":t["url"],"headers":pairs(t,"headers")})
            };
        }
        // Keep the secrets off the command line. The handle outlives the child.
        let file = tempfile::Builder::new()
            .prefix("t3-")
            .suffix(".json")
            .tempfile()?;
        serde_json::to_writer(file.as_file(), &doc)?;
        Ok(Some(file))
    }
    pub fn acp(&self, http: bool) -> Vec<Value> {
        self.servers.iter().filter_map(|(name,t)|{
            if t["type"]=="stdio"{Some(json!({"name":name,"command":t["command"],"args":t["args"],"env":variables(t,"env")}))}
            else if http{Some(json!({"name":name,"type":"http","url":t["url"],"headers":variables(t,"headers")}))}
            else{bridge::spec(name,t)}
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_variable_skips_server_without_default() {
        let mut t = json!({"command":"example","type":"stdio","args":["\x24{T3CODE_SECRET:-blank}"],"env":[{"name":"x","value":"\x24{env:T3CODE_SECRET}"}]});
        assert!(!expand(&mut t).unwrap());
        assert_eq!(t["args"][0], "blank");
        assert!(!expand(&mut json!({"url":"https://example.org","type":"http","headers":[{"value":"\x24{T3CODE_UNKNOWN}"}]})).unwrap());
        assert!(settings::address("http://untrusted.example").is_err());
        assert!(settings::address("http://127.0.0.1:10100/mcp").is_ok());
    }
}
