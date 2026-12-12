use super::*;
use crate::sessions;
use rusqlite::OptionalExtension;
use std::collections::{HashMap, HashSet};

fn field<'a>(v: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    v[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max && !s.contains('\0'))
}

fn configuration(row: &Value) -> Option<Value> {
    let id = field(row, "providerId", 256)?;
    let supported = row["supported"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= 64)
        .take(16)
        .collect::<Vec<_>>();
    let current = &row["current"];
    let config = field(current, "apiType", 64)
        .zip(field(current, "baseUrl", 2048).filter(|s| auth::web(s)))
        .map(|(api, url)| {
            let mut url = url::Url::parse(url).unwrap();
            url.set_query(None);
            url.set_fragment(None);
            json!({"apiType":api,"baseUrl":url.as_str()})
        });
    Some(
        json!({"providerId":id,"supported":supported,"required":row["required"]==true,"current":config}),
    )
}

async fn providers(conn: &mut Client, method: &str, input: &Value) -> Result<Value> {
    ensure!(
        conn.hello["agentCapabilities"]["providers"].is_object(),
        Failure("providers_unsupported")
    );
    let list = conn.call("providers/list", json!({})).await?;
    let providers = list["providers"]
        .as_array()
        .context("Invalid provider list")?
        .iter()
        .filter_map(configuration)
        .take(64)
        .collect::<Vec<_>>();
    if method == "server.listAcpRegistryProviders" {
        return Ok(json!({"providers":providers}));
    }
    let provider = required(input, "providerId")?;
    let current = providers
        .iter()
        .find(|v| v["providerId"] == provider)
        .context("Unknown ACP provider")?;
    if method == "server.disableAcpRegistryProvider" {
        ensure!(
            current["required"] != true,
            "Cannot disable a required provider"
        );
        conn.call("providers/disable", json!({"providerId":provider}))
            .await?;
        return Ok(json!({"disabled":true}));
    }
    let protocol = required(input, "apiType")?;
    let url = required(input, "baseUrl")?;
    ensure!(
        current["supported"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == protocol)),
        "Unsupported provider protocol"
    );
    ensure!(
        auth::web(url) && url.len() <= 2048,
        "Use HTTPS or a local URL without embedded credentials"
    );
    let mut request = json!({"providerId":provider,"apiType":protocol,"baseUrl":url});
    if let Some(headers) = input.get("headers") {
        let map = headers.as_object().context("Headers must be an object")?;
        ensure!(map.len() <= 64, "Too many headers");
        for (key, value) in map {
            let text = value.as_str().context("Invalid header value")?;
            ensure!(
                key.len() <= 128
                    && text.len() <= 8192
                    && reqwest::header::HeaderName::from_bytes(key.as_bytes()).is_ok()
                    && reqwest::header::HeaderValue::from_str(text).is_ok(),
                "Invalid header"
            );
        }
        request["headers"] = headers.clone();
    }
    conn.call("providers/set", request).await?;
    Ok(json!({"configured":true}))
}

struct Page {
    items: Vec<Value>,
    cursor: Option<String>,
}

fn session(item: &Value, cwd: &Path) -> Option<Value> {
    let id = field(item, "sessionId", 1024)?;
    let dir = item["cwd"]
        .as_str()
        .filter(|v| v.len() <= 4096 && Path::new(v).is_absolute())?;
    if Path::new(dir) != cwd && Path::new(dir).canonicalize().ok().as_deref() != Some(cwd) {
        return None;
    }
    let extra = item["additionalDirectories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| s.len() <= 4096 && !s.trim().is_empty())
        .take(32)
        .collect::<Vec<_>>();
    Some(
        json!({"sessionId":id,"cwd":cwd,"additionalDirectories":extra,"title":field(item,"title",1024),"updatedAt":field(item,"updatedAt",128),"importedThreadId":null}),
    )
}

async fn page(conn: &mut Client, cwd: &Path, cursor: Option<&str>) -> Result<Page> {
    ensure!(
        conn.hello["agentCapabilities"]["sessionCapabilities"]["list"].is_object(),
        Failure("session_list_unsupported")
    );
    let mut p = json!({"cwd":cwd});
    if let Some(c) = cursor {
        ensure!(c.len() <= 65536, "Invalid session cursor");
        p["cursor"] = json!(c);
    }
    let raw = conn.call("session/list", p).await?;
    let rows = raw["sessions"].as_array().context("Invalid session list")?;
    ensure!(rows.len() <= 16384, "Too many sessions");
    let next = raw["nextCursor"].as_str();
    ensure!(
        next.is_none_or(|c| c.len() <= 65536),
        "Invalid agent cursor"
    );
    let mut seen = HashSet::new();
    let items = rows
        .iter()
        .filter_map(|r| session(r, cwd))
        .filter(|r| seen.insert(r["sessionId"].clone()))
        .collect();
    Ok(Page {
        items,
        cursor: next.map(str::to_owned),
    })
}

async fn locate(conn: &mut Client, cwd: &Path, id: &str) -> Result<Value> {
    let mut current = None;
    let mut seen = HashSet::new();
    for _ in 0..64 {
        let list = page(conn, cwd, current.as_deref()).await?;
        if let Some(found) = list.items.into_iter().find(|row| row["sessionId"] == id) {
            return Ok(found);
        }
        let Some(next) = list.cursor else {
            break;
        };
        if !seen.insert(next.clone()) {
            break;
        }
        current = Some(next);
    }
    bail!("Session is not listed for the selected project")
}

// An agent may return more than the 256 rows the UI accepts in one page.
// Carry only a keyed reference to the offset, not opaque agent data, in a
// continuation. Re-read that page so agents never become a second history DB.
async fn list(
    host: &Host,
    conn: &mut Client,
    cwd: &Path,
    instance: &str,
    input: &Value,
) -> Result<Value> {
    let project = required(input, "projectId")?;
    let cursor = input["cursor"].as_str();
    let mut prior = None;
    if let Some(key) = cursor.and_then(|s| s.strip_prefix("t3-acp:"))
        && let Some(state) = host.database.record("acp-pages", key)?
        && state["instance"] == instance
        && state["project"] == project
    {
        prior = Some(state);
    }
    let start = prior
        .as_ref()
        .and_then(|s| s["start"].as_u64())
        .unwrap_or_default() as usize;
    let cursor = if let Some(state) = &prior {
        state["cursor"].as_str()
    } else {
        cursor
    };
    let response = page(conn, cwd, cursor).await?;
    let has_more = response.items.len() > start + 256;
    let mut items = response
        .items
        .into_iter()
        .skip(start)
        .take(256)
        .collect::<Vec<_>>();
    let imported=host.database.read(|db|{
        let mut q=db.prepare("SELECT n.session,t.id,json_array_length(t.data,'$.messages')=0 FROM native_sessions n JOIN threads t ON n.thread=t.id
            WHERE n.provider=? AND t.project=? AND t.summary->>'deletedAt' IS NULL")?;
        let rows=q.query_map((instance,project),|r|Ok((r.get::<_,String>(0)?,(r.get::<_,String>(1)?,r.get::<_,bool>(2)?))))?;
        Ok(rows.collect::<rusqlite::Result<HashMap<_,_>>>()?)
    })?;
    for item in &mut items {
        if let Some((id, pending)) = imported.get(required(item, "sessionId")?) {
            item["importedThreadId"] = json!(id);
            if *pending {
                item["nativeHistoryPending"] = json!(true);
            }
        }
    }
    let next = if has_more {
        let state =
            json!({"instance":instance,"project":project,"cursor":cursor,"start":start+256});
        let key = digest(state.to_string());
        host.database.put("acp-pages", &key, &state)?;
        Some(format!("t3-acp:{key}"))
    } else {
        response.cursor
    };
    let caps = &conn.hello["agentCapabilities"];
    let sessions = &caps["sessionCapabilities"];
    let mut result = json!({"sessions":items,"nextCursor":null,"canLoad":caps["loadSession"]==true,
        "canResume":sessions["resume"].is_object(),"canDelete":sessions["delete"].is_object()});
    if let Some(next) = next {
        result[if next.len() > 2048 {
            "longNextCursor"
        } else {
            "nextCursor"
        }] = json!(next);
    }
    Ok(result)
}

pub(super) async fn request(
    host: &Host,
    mut conn: Client,
    cwd: &Path,
    profile: &Value,
    method: &str,
    input: &Value,
) -> Result<Value> {
    let instance = required(input, "instanceId")?;
    let project = required(input, "projectId")?;
    match method {
        "server.listAcpRegistryProviders"
        | "server.setAcpRegistryProvider"
        | "server.disableAcpRegistryProvider" => return providers(&mut conn, method, input).await,
        "server.listAcpRegistrySessions" => {
            return list(host, &mut conn, cwd, instance, input).await;
        }
        "server.importAcpRegistrySession" | "server.deleteAcpRegistrySession" => {}
        _ => bail!("Unknown ACP operation"),
    }
    let id = required(input, "sessionId")?;
    let _guard = host.setup.acp_session.lock().await;
    let mut found = locate(&mut conn, cwd, id).await?;
    let caps = &conn.hello["agentCapabilities"];
    let binding=host.database.read(|db|Ok(db.query_row("SELECT t.id,t.project,json_array_length(t.data,'$.messages') FROM native_sessions n JOIN threads t ON t.id=n.thread
        WHERE n.provider=? AND n.session=? AND t.summary->>'deletedAt' IS NULL LIMIT 1",(instance,id),
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).optional()?))?;
    if method == "server.deleteAcpRegistrySession" {
        ensure!(
            caps["sessionCapabilities"]["delete"].is_object(),
            Failure("session_delete_unsupported")
        );
        ensure!(binding.is_none(), "Remove the linked T3 thread first");
        conn.call("session/delete", json!({"sessionId":id})).await?;
        return Ok(json!({"deleted":true}));
    }
    if let Some((thread, owner, messages)) = binding {
        ensure!(
            owner == project,
            "Session already imported into a different project"
        );
        if messages > 0 || caps["loadSession"] != true {
            return Ok(json!({"threadId":thread,"imported":false}));
        }
    }
    let method = if caps["loadSession"] == true {
        "session/load"
    } else if caps["sessionCapabilities"]["resume"].is_object() {
        "session/resume"
    } else {
        bail!(Failure("session_resume_unsupported"))
    };
    let replay = conn
        .call(method, json!({"sessionId":id,"cwd":cwd,"mcpServers":[]}))
        .await?;
    if let Some(title) = field(input, "title", 1024) {
        found["title"] = json!(title);
    }
    let model = field(&replay["models"], "currentModelId", 512).unwrap_or("default");
    sessions::acp(
        host,
        sessions::AcpImport {
            instance,
            project,
            cwd,
            profile,
            session: &found,
            model,
            history: conn.history,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn does_not_reflect_authorization_or_query() {
        let source = json!({"providerId":"agent","supported":["openai"],"current":{"apiType":"openai","baseUrl":"https://example.com/api?secret=1",
            "headers":{"Authorization":"secret"}}});
        let result = configuration(&source).unwrap();
        assert_eq!(result["current"]["baseUrl"], "https://example.com/api");
        assert!(!result.to_string().contains("secret"));
        assert!(!auth::web("file:///tmp"));
        assert!(!auth::web("https://u:p@example.com"));
    }
}
