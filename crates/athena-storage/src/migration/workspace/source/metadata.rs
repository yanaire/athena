use super::{
    field, label, migration, parse, safe_text, source_key, string_at, valid_id, Bot, Builder,
    Provider, ReauthItem, Result, Scan,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use url::Url;

impl Builder<'_> {
    pub(super) fn record(
        &mut self,
        kind: &str,
        id: &str,
        project: &str,
        session: &str,
        run: Option<&str>,
        raw: &str,
    ) -> Result<()> {
        let category = record_category(kind);
        let key = format!("{kind}:{id}");
        let value = parse(raw);
        let Some(value) = value.as_ref().filter(|value| {
            valid_id(id)
                && self.scoped_session(session, project)
                && value["id"] == id
                && value["projectId"] == project
                && value["sessionId"] == session
                && value.get("runId").is_none_or(|value| value.as_str() == run)
        }) else {
            self.archive(category, &key, "invalid_record_scope", raw, None);
            return Ok(());
        };
        match kind {
            "agent_session" => {
                self.tree(id, project, value, raw)?;
                self.archive(
                    category,
                    &key,
                    "historical_worker_session",
                    raw,
                    Some(value),
                );
            }
            "agent" | "bot" | "bot_profile" => self.bot(&key, id, project, value, raw),
            "memory" | "note" | "research_note" | "bot_memory" => {
                let content = field(value, &["text", "body", "note", "memory"]).unwrap_or("");
                self.note(
                    &key,
                    project,
                    Some(session),
                    field(value, &["title", "name"]).unwrap_or("Legacy research note"),
                    content,
                );
                self.archive(
                    category,
                    &key,
                    "historical_research_record",
                    raw,
                    Some(value),
                );
            }
            "file" | "artifact" => self.file_record(kind, id, project, session, value, raw)?,
            "extension" | "plugin" | "skill" | "mcp" | "mcp_server" => {
                self.extension(&key, kind, value, raw);
            }
            "permission" | "permission_grant" | "grant" => self.grant(&key, value, raw),
            "schedule" | "reminder" => self.schedule(&key, project, value, raw),
            "model_profile" | "provider_profile" => self.provider(&key, id, value, raw),
            "run" => {
                self.run_projects.insert(id.into(), project.into());
                self.archive(
                    category,
                    &key,
                    "historical_execution_record",
                    raw,
                    Some(value),
                );
            }
            "research_evidence" | "research_review" | "research_input" => {
                self.research_note(&key, kind, project, Some(session), value);
                self.archive(
                    category,
                    &key,
                    "historical_research_record",
                    raw,
                    Some(value),
                );
            }
            "research_receipt" | "mission_trial" | "verification" => {
                self.archive(
                    category,
                    &key,
                    "historical_research_record",
                    raw,
                    Some(value),
                );
            }
            _ => self.archive(category, &key, "read_only_legacy_record", raw, Some(value)),
        }
        Ok(())
    }

    pub(super) fn metadata(&mut self, key: &str, raw: &str) -> Result<()> {
        if key == "revision" {
            return Ok(());
        }
        let Some(value) = parse(raw) else {
            self.archive("unsupported_metadata", key, "invalid_metadata", raw, None);
            return Ok(());
        };
        if let Some(project) = key.strip_prefix("athena.research.v1:") {
            if self.projects.contains(project)
                && value["projectId"] == project
                && value["schemaVersion"] == 1
            {
                for (name, title) in [
                    ("projectMemory", "Legacy project memory"),
                    ("agentMemory", "Legacy worker memory"),
                ] {
                    if let Some(rows) = value[name].as_array() {
                        for (index, row) in rows.iter().enumerate() {
                            let session = row["createdBy"]["sessionId"]
                                .as_str()
                                .filter(|session| self.scoped_session(session, project));
                            if row["createdBy"]["projectId"]
                                .as_str()
                                .is_some_and(|scope| scope != project)
                            {
                                continue;
                            }
                            if let Some(text) = row["text"].as_str() {
                                self.note(
                                    &format!("{key}:{name}:{index}"),
                                    project,
                                    session,
                                    title,
                                    text,
                                );
                            }
                        }
                    }
                }
                for (name, kind, context) in [
                    ("evidence", "research_evidence", "createdBy"),
                    ("reviews", "research_review", "requestedBy"),
                ] {
                    for (index, row) in value[name].as_array().into_iter().flatten().enumerate() {
                        if row[context]["projectId"]
                            .as_str()
                            .is_some_and(|scope| scope != project)
                        {
                            continue;
                        }
                        let session = row[context]["sessionId"]
                            .as_str()
                            .filter(|session| self.scoped_session(session, project));
                        self.research_note(
                            &format!("{key}:{name}:{index}"),
                            kind,
                            project,
                            session,
                            row,
                        );
                    }
                }
                self.archive(
                    "research_ledger",
                    key,
                    "historical_research_record",
                    raw,
                    Some(&value),
                );
            } else {
                self.archive("research_ledger", key, "invalid_research_scope", raw, None);
            }
        } else if let Some(parts) = key.strip_prefix("papers.v1:").and_then(parse) {
            let project = parts[0].as_str().unwrap_or_default();
            let kind = parts[1].as_str().unwrap_or_default();
            let item_id = parts.get(2).and_then(Value::as_str);
            if self.projects.contains(project)
                && value["projectId"]
                    .as_str()
                    .is_none_or(|scope| scope == project)
            {
                self.manuscript(key, project, kind, item_id, &value, raw);
            } else {
                self.archive("manuscript", key, "invalid_manuscript_scope", raw, None);
            }
        } else if let Some(revision) = key.strip_prefix("extensions:package:") {
            let manifest = value.get("manifest").unwrap_or(&value);
            self.extension(revision, "plugin", manifest, raw);
            for (name, kind) in [("skills", "skill"), ("mcpServers", "mcp_server")] {
                if let Some(items) = manifest[name].as_array() {
                    for (index, item) in items.iter().enumerate() {
                        self.extension(
                            &format!("{revision}:{kind}:{index}"),
                            kind,
                            item,
                            &item.to_string(),
                        );
                    }
                }
            }
        } else if key.starts_with("extensions:project:") {
            let descriptor = json!({
                "project_configuration": super::redacted(&value, true),
                "enabled": false,
                "status": "disabled_pending_approval",
            });
            self.archive(
                "extension_configuration",
                key,
                "requires_reapproval",
                raw,
                Some(&descriptor),
            );
        } else if let Some(run) = key.strip_prefix("research.autonomy:") {
            if value["nextAttemptAt"].is_number() {
                let project = self.run_projects.get(run).cloned().unwrap_or_default();
                self.schedule(key, &project, &value, raw);
            } else {
                self.archive(
                    "research_continuation",
                    key,
                    "historical_research_record",
                    raw,
                    Some(&value),
                );
            }
        } else if let Some(project) = key
            .strip_prefix("library.v1:")
            .filter(|p| self.projects.contains(*p))
        {
            self.library(key, project, &value, raw)?;
        } else if matches!(key, "activeProject" | "activeSession")
            || key.starts_with("create-project:")
            || key.starts_with("bibliography.v1:")
            || key.starts_with("experiment.")
            || key.starts_with("research.")
            || key.starts_with("paper.")
            || key.starts_with("verification.")
            || key.starts_with("flow.resume:")
        {
            self.archive(
                "workspace_metadata",
                key,
                "read_only_legacy_metadata",
                raw,
                Some(&value),
            );
        } else {
            let kind = key.split([':', '.']).next().unwrap_or("");
            let project = value["projectId"].as_str().unwrap_or_default();
            match kind {
                "provider_profile" | "provider_profiles" | "model_profile" | "model_profiles"
                | "provider" => {
                    self.metadata_values(key, &value, |builder, id, row, raw| {
                        let profile_id = row["id"].as_str().unwrap_or(id);
                        builder.provider(id, profile_id, row, raw);
                    });
                }
                "extension" | "extensions" | "plugin" | "plugins" | "skill" | "skills" | "mcp"
                | "mcp_server" => {
                    self.metadata_values(key, &value, |builder, id, row, raw| {
                        builder.extension(id, kind, row, raw)
                    });
                }
                "permission" | "permissions" | "permission_grant" | "permission_grants"
                | "grant" | "grants" => {
                    self.metadata_values(key, &value, |builder, id, row, raw| {
                        builder.grant(id, row, raw)
                    });
                }
                "schedule" | "schedules" | "reminder" | "reminders" => {
                    self.metadata_values(key, &value, |builder, id, row, raw| {
                        builder.schedule(
                            id,
                            row["projectId"].as_str().unwrap_or(project),
                            row,
                            raw,
                        );
                    });
                }
                "bot" | "bots" | "bot_profile" => {
                    self.metadata_values(key, &value, |builder, id, row, raw| {
                        builder.bot(
                            id,
                            row["id"].as_str().unwrap_or(id),
                            row["projectId"].as_str().unwrap_or(project),
                            row,
                            raw,
                        );
                    });
                }
                "memory" | "note" | "notes" | "research_note" | "research_notes" => {
                    self.metadata_values(key, &value, |builder, id, row, raw| {
                        let scope = row["projectId"].as_str().unwrap_or(project);
                        if builder.projects.contains(scope) {
                            let session = row["sessionId"]
                                .as_str()
                                .filter(|id| builder.scoped_session(id, scope));
                            let title =
                                field(row, &["title", "name"]).unwrap_or("Legacy research note");
                            if let Some(text) = field(row, &["text", "body", "note", "memory"]) {
                                builder.note(id, scope, session, title, text);
                            }
                        }
                        builder.archive(
                            "research_note",
                            id,
                            "historical_research_record",
                            raw,
                            Some(row),
                        );
                    });
                }
                _ => self.archive(
                    "unsupported_metadata",
                    key,
                    "read_only_legacy_metadata",
                    raw,
                    Some(&value),
                ),
            }
        }
        Ok(())
    }

    fn metadata_values(
        &mut self,
        key: &str,
        value: &Value,
        mut accept: impl FnMut(&mut Self, &str, &Value, &str),
    ) {
        if let Some(rows) = value.as_array() {
            for (index, row) in rows.iter().enumerate() {
                accept(self, &format!("{key}:{index}"), row, &row.to_string());
            }
        } else {
            accept(self, key, value, &value.to_string());
        }
    }

    fn research_note(
        &mut self,
        key: &str,
        kind: &str,
        project: &str,
        session: Option<&str>,
        row: &Value,
    ) {
        let value = row
            .get("value")
            .filter(|value| value.is_object())
            .unwrap_or(row);
        let (title, fields, arrays): (&str, &[&str], &[&str]) = match kind {
            "research_evidence" => (
                field(value, &["title"]).unwrap_or("Legacy research evidence"),
                &["summary"],
                &[],
            ),
            "research_review" => (
                "Legacy research review",
                &["question", "verdict"],
                &["checks", "findings"],
            ),
            _ => (
                "Legacy research input",
                &["reason", "answer", "decision"],
                &[],
            ),
        };
        let mut details: Vec<&str> = fields
            .iter()
            .filter_map(|key| value[*key].as_str())
            .collect();
        for key in arrays {
            details.extend(
                value[*key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(32),
            );
        }
        let details = details
            .into_iter()
            .map(|field| super::bounded(field, 8192))
            .collect::<Vec<_>>()
            .join("\n\n");
        self.note(key, project, session, title, &details);
    }

    fn bot(&mut self, key: &str, id: &str, project: &str, value: &Value, raw: &str) {
        if self.projects.contains(project)
            && valid_id(id)
            && self.bot_ids.insert((project.into(), id.into()))
        {
            let role = match field(value, &["role", "workerRole"]) {
                Some("parent" | "coordinator" | "overall") => "overall",
                Some("mission" | "research") => "mission",
                Some("review" | "reviewer" | "verification") => "reviewer",
                _ => "worker",
            };
            self.data.bots.push(Bot {
                source_key: source_key(&["bot", key]),
                id: id.into(),
                project: project.into(),
                name: label(field(value, &["name", "title"]), "Legacy worker"),
                role: role.into(),
                instructions: safe_text(field(value, &["instructions", "prompt"]).unwrap_or("")),
                memory: safe_text(field(value, &["memory"]).unwrap_or("")),
            });
        }
        self.archive("bot", key, "historical_worker_descriptor", raw, Some(value));
    }

    fn extension(&mut self, key: &str, kind: &str, value: &Value, raw: &str) {
        self.data.plan.counts.extensions += 1;
        let display = label(field(value, &["name", "label", "id"]), "Legacy extension");
        self.review(kind, key, display.clone());
        let descriptor = json!({
            "id": value["id"].as_str().filter(|id| valid_id(id)),
            "name": display,
            "kind": kind,
            "version": value["version"],
            "revision": value["revision"],
            "description": value["description"],
            "transport": value["transport"],
            "roles": value["roles"],
            "required_capabilities": value["requiredCapabilities"],
            "allowed_tools": value["allowedTools"],
            "enabled": false,
            "status": "disabled_pending_approval",
        });
        self.archive(
            "extension",
            key,
            "requires_reapproval",
            raw,
            Some(&descriptor),
        );
    }

    fn provider(&mut self, key: &str, id: &str, value: &Value, raw: &str) {
        let Some(provider_id) =
            field(value, &["provider", "adapterId", "adapter_id"]).filter(|id| {
                valid_id(id)
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            })
        else {
            self.archive(
                "provider_profile",
                key,
                "invalid_provider_profile",
                raw,
                Some(value),
            );
            return;
        };
        if !valid_id(id) || !self.provider_ids.insert(id.into()) {
            self.archive(
                "provider_profile",
                key,
                "duplicate_or_invalid_provider_profile",
                raw,
                Some(value),
            );
            return;
        }
        let name = label(
            field(value, &["name", "displayName", "display_name"]),
            "Legacy model profile",
        );
        let endpoint = field(value, &["endpoint", "baseUrl", "baseURL"]).and_then(safe_endpoint);
        let origin = endpoint
            .as_ref()
            .filter(|url| url.scheme() == "https")
            .map(|url| url.origin().ascii_serialization());
        let api_key_env = field(value, &["apiKeyEnv", "api_key_env"])
            .filter(|name| {
                name.len() <= 128
                    && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && super::redact_credentials(name) == *name
            })
            .map(str::to_owned);
        let legacy_auth = field(value, &["authMode", "auth_mode"]);
        let (auth, api_key_origin, api_key_env) = match (legacy_auth, origin, api_key_env) {
            (Some("none"), _, _) => ("none", None, None),
            (None, _, _)
                if matches!(provider_id, "local" | "ollama" | "lm-studio" | "lmstudio") =>
            {
                ("none", None, None)
            }
            (Some("env_var"), Some(origin), Some(env)) => ("env_var", Some(origin), Some(env)),
            (Some("chatgpt" | "oauth" | "oauth_official_unavailable"), _, _) => {
                ("oauth_official_unavailable", None, None)
            }
            (_, Some(origin), _) => ("api_key", Some(origin), None),
            _ => ("oauth_official_unavailable", None, None),
        };
        if auth != "none" || contains_credentials(value) {
            self.data.plan.reauth_required.push(ReauthItem {
                provider_id: provider_id.into(),
                profile_name: name.clone(),
                reason: "Legacy credentials require a new authorization.".into(),
            });
        }
        let adapter_id = if provider_id.starts_with("compatible") {
            "openai-compatible"
        } else if provider_id == "local" {
            "ollama"
        } else {
            provider_id
        };
        self.data.providers.push(Provider {
            source_key: source_key(&["provider", key]),
            id: id.into(),
            adapter_id: adapter_id.into(),
            name,
            endpoint: endpoint.map(Into::into),
            auth_mode: auth.into(),
            api_key_origin,
            api_key_env,
            default_model: field(value, &["modelId", "defaultModel", "default_model"])
                .filter(|id| valid_id(id))
                .map(str::to_owned),
        });
        self.archive(
            "provider_profile",
            key,
            "historical_provider_configuration",
            raw,
            Some(value),
        );
    }

    pub(super) fn connections(&mut self, db: &Connection) -> Result<String> {
        let mut scan = Scan::new("athena-legacy-connections-rows-v1");
        let mut recognized = std::collections::BTreeSet::new();
        scan.rows(db, "schema", "SELECT type,name,sql FROM main.sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY type,name", |row| {
            let kind = string_at(row, 0)?;
            let name = string_at(row, 1)?;
            if kind == "table" && matches!(name, "model_profiles" | "compatible_providers" | "config" | "worker_model_preferences" | "model_profile_default") {
                if !string_at(row, 2)?.trim_start().get(..12).is_some_and(|ddl| ddl.eq_ignore_ascii_case("CREATE TABLE")) {
                    return Err(migration::unsupported_schema());
                }
                recognized.insert(name.to_owned());
            } else {
                self.archive("connections_schema", name, "unsupported_connections_object", string_at(row, 2)?, None);
            }
            Ok(())
        })?;
        let mut endpoints = std::collections::BTreeMap::new();
        if recognized.contains("compatible_providers") {
            scan.rows(
                db,
                "compatible_providers",
                "SELECT id,body FROM main.compatible_providers ORDER BY id",
                |row| {
                    let id = string_at(row, 0)?;
                    let raw = string_at(row, 1)?;
                    if let Some(value) =
                        parse(raw).filter(|value| value["id"] == id && valid_id(id))
                    {
                        if let Some(endpoint) = value["endpoint"].as_str().and_then(safe_endpoint) {
                            endpoints.insert(id.to_owned(), endpoint.to_string());
                        }
                        self.archive(
                            "compatible_provider",
                            id,
                            "historical_provider_configuration",
                            raw,
                            Some(&value),
                        );
                    } else {
                        self.archive(
                            "compatible_provider",
                            id,
                            "invalid_provider_configuration",
                            raw,
                            None,
                        );
                    }
                    Ok(())
                },
            )?;
        }
        if recognized.contains("model_profiles") {
            scan.rows(
                db,
                "model_profiles",
                "SELECT id,revision,body FROM main.model_profiles ORDER BY id",
                |row| {
                    let id = string_at(row, 0)?;
                    let revision = row.get::<_, i64>(1).map_err(migration::sql_error)?;
                    let raw = string_at(row, 2)?;
                    if let Some(mut value) = parse(raw)
                        .filter(|value| value["id"] == id && value["revision"] == revision)
                    {
                        if value["endpoint"].is_null() {
                            if let Some(endpoint) = value["provider"]
                                .as_str()
                                .and_then(|provider| endpoints.get(provider))
                            {
                                value["endpoint"] = Value::String(endpoint.clone());
                            }
                        }
                        self.provider(&format!("connections:{id}"), id, &value, raw);
                    } else {
                        self.archive(
                            "provider_profile",
                            id,
                            "invalid_provider_profile",
                            raw,
                            None,
                        );
                    }
                    Ok(())
                },
            )?;
        }
        if recognized.contains("config") {
            scan.rows(
                db,
                "config",
                "SELECT singleton,id,revision,configuration FROM main.config ORDER BY singleton",
                |row| {
                    let id = string_at(row, 1)?;
                    let raw = string_at(row, 3)?;
                    if let Some(value) = parse(raw) {
                        self.provider(&format!("connections_config:{id}"), id, &value, raw);
                    } else {
                        self.archive(
                            "connection_config",
                            id,
                            "invalid_provider_configuration",
                            raw,
                            None,
                        );
                    }
                    Ok(())
                },
            )?;
        }
        if recognized.contains("worker_model_preferences") {
            scan.rows(
                db,
                "worker_model_preferences",
                "SELECT role,profile,thinking FROM main.worker_model_preferences ORDER BY role",
                |row| {
                    let role = string_at(row, 0)?;
                    let profile = string_at(row, 1)?;
                    let value = json!({"role":role,"profileId":profile});
                    self.archive(
                        "worker_model_preference",
                        role,
                        "historical_provider_configuration",
                        &value.to_string(),
                        Some(&value),
                    );
                    Ok(())
                },
            )?;
        }
        if recognized.contains("model_profile_default") {
            scan.rows(
                db,
                "model_profile_default",
                "SELECT singleton,id FROM main.model_profile_default ORDER BY singleton",
                |row| {
                    let profile = row
                        .get::<_, Option<String>>(1)
                        .map_err(migration::sql_error)?;
                    let value = json!({"profileId":profile});
                    self.archive(
                        "model_profile_default",
                        "default",
                        "historical_provider_configuration",
                        &value.to_string(),
                        Some(&value),
                    );
                    Ok(())
                },
            )?;
        }
        Ok(format!("{:x}", sha2::Digest::finalize(scan.digest)))
    }
}

fn record_category(kind: &str) -> &'static str {
    match kind {
        "run" | "task" | "attempt" | "agent_session" | "spawn" | "send" | "retry" | "process"
        | "tool" | "event" | "pi_event" => "execution_record",
        "research_receipt" => "research_receipt",
        "research_evidence" | "research_review" | "research_input" | "mission_trial"
        | "verification" | "memory" | "note" | "research_note" | "bot_memory" => "research_record",
        "agent" | "bot" | "bot_profile" => "bot",
        "artifact" => "artifact",
        "file" => "file",
        "schedule" | "reminder" => "schedule",
        "permission" | "permission_grant" | "grant" => "permission_grant",
        "extension" | "plugin" | "skill" | "mcp" | "mcp_server" => "extension",
        "model_profile" | "provider_profile" => "provider_profile",
        _ => "unsupported_record",
    }
}

fn safe_endpoint(raw: &str) -> Option<Url> {
    if raw.len() > 2048
        || raw.chars().any(char::is_control)
        || super::redact_credentials(raw) != raw
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    ((url.scheme() == "https" || url.scheme() == "http" && local)
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn contains_credentials(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            let key: String = key
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|letter| letter.to_ascii_lowercase())
                .collect();
            (!value.is_null()
                && matches!(
                    key.as_str(),
                    "apikey"
                        | "token"
                        | "accesstoken"
                        | "refreshtoken"
                        | "password"
                        | "authorization"
                        | "secret"
                        | "credential"
                        | "credentials"
                        | "clientsecret"
                        | "privatekey"
                ))
                || contains_credentials(value)
        }),
        Value::Array(values) => values.iter().any(contains_credentials),
        Value::String(value) => super::redact_credentials(value) != *value,
        _ => false,
    }
}
