use super::{
    LegacyWorkspaceDetection, MigrationCounts, ReapprovalItem, ReauthItem, WorkspaceMigrationPlan,
};
use crate::{
    desktop::checked_name,
    migration::{self, pi_archive, pi_tree},
    Result,
};
use athena_core::EngineError;
use rusqlite::{types::ValueRef, Connection, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

mod assets;
mod io;
mod metadata;

use io::Root;
use pi_archive::redact::redact_credentials;

const SOURCE_LABEL: &str = "Legacy Athena workspace";
const WORKSPACE: &str = "workspace.sqlite";
const CONNECTIONS: &str = "connections.sqlite";
const MAX_ROW_BYTES: usize = 24 * 1024 * 1024;
const MAX_DATABASE_BYTES: usize = 256 * 1024 * 1024;
const MAX_EXTERNAL_BYTES: usize = 256 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;

pub(super) struct Capture {
    pub plan: WorkspaceMigrationPlan,
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    pub trees: Vec<Tree>,
    pub bots: Vec<Bot>,
    pub notes: Vec<Note>,
    pub providers: Vec<Provider>,
    pub artifacts: Vec<Artifact>,
    pub schedules: Vec<Schedule>,
    pub archives: Vec<Archive>,
}

pub(super) struct Project {
    pub source_key: String,
    pub id: String,
    pub name: String,
}

pub(super) struct Session {
    pub source_key: String,
    pub id: String,
    pub project: String,
    pub name: String,
}

pub(super) struct Tree {
    pub source_key: String,
    pub id: String,
    pub project: String,
    pub receipt: pi_tree::PiTreeReceipt,
    pub bytes: Vec<u8>,
}

pub(super) struct Bot {
    pub source_key: String,
    pub id: String,
    pub project: String,
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub memory: String,
}

pub(super) struct Note {
    pub source_key: String,
    pub project: String,
    pub session: Option<String>,
    pub title: String,
    pub body: String,
}

pub(super) struct Provider {
    pub source_key: String,
    pub id: String,
    pub adapter_id: String,
    pub name: String,
    pub endpoint: Option<String>,
    pub auth_mode: String,
    pub api_key_origin: Option<String>,
    pub api_key_env: Option<String>,
    pub default_model: Option<String>,
}

pub(super) struct Artifact {
    pub source_key: String,
    pub project: String,
    pub session: Option<String>,
    pub name: String,
    pub content_type: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

pub(super) struct BufferedManuscriptVersion {
    pub version: Option<String>,
    pub base_version: Option<String>,
    pub created_at_epoch: Option<i64>,
    pub created_at_text: Option<String>,
    pub artifact: Artifact,
}

pub(super) struct Schedule {
    pub source_key: String,
    pub project: String,
    pub message: String,
    pub interval_seconds: i64,
    pub next_due_at: i64,
}

pub(super) struct Archive {
    pub source_key: String,
    pub category: String,
    pub source_id: String,
    pub reason: String,
    pub redacted_body: String,
    pub source_sha256: String,
}

pub(super) fn detect(path: &Path) -> Result<LegacyWorkspaceDetection> {
    let absolute = std::path::absolute(path).map_err(|_| path_error())?;
    let mut inventory = BTreeMap::new();
    let mut detected = false;
    let mut source_fingerprint = None;
    if let Some(root) = Root::open(path)? {
        for (name, directory, kind) in [
            (WORKSPACE, false, "workspace_database"),
            (CONNECTIONS, false, "connections_database"),
            ("sessions", true, "session_directory"),
            ("agents", true, "worker_session_directory"),
            ("projects", true, "project_directory"),
            ("analysis-files", true, "analysis_directory"),
            ("auth", true, "credential_directory"),
            ("auth.json", false, "credential_configuration"),
            ("models.json", false, "model_configuration"),
        ] {
            match fs::symlink_metadata(root.path.join(name)) {
                Ok(info) if io::ordinary(&info, directory) => {
                    inventory.insert(kind.to_owned(), 1);
                    detected |= name == WORKSPACE;
                }
                Ok(_) if name != WORKSPACE => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                _ => return Err(path_error()),
            }
        }
        if detected {
            source_fingerprint = Some(super::source_fingerprint(&root.path));
        }
    }
    Ok(LegacyWorkspaceDetection {
        detected,
        source_dir: absolute.to_str().ok_or_else(path_error)?.to_owned(),
        source_dir_label: SOURCE_LABEL.to_owned(),
        inventory,
        source_fingerprint,
    })
}

pub(super) fn read(path: &Path) -> Result<Capture> {
    let root = Root::open(path)?.ok_or_else(missing)?;
    io::database(&root, WORKSPACE, |db| capture_root(db, &root))?.ok_or_else(missing)
}

pub(super) fn capture(db: &Connection, path: &Path) -> Result<Capture> {
    capture_root(db, &Root::open(path)?.ok_or_else(missing)?)
}

fn path_error() -> EngineError {
    EngineError::new(
        "legacy_workspace_path",
        "Expected a confined readable legacy workspace path.",
    )
}

fn missing() -> EngineError {
    EngineError::new(
        "legacy_workspace_missing",
        "No legacy workspace database was found.",
    )
}

fn limit() -> EngineError {
    EngineError::new(
        "legacy_workspace_limit",
        "The workspace exceeds migration capture limits.",
    )
}

struct Scan {
    digest: Sha256,
    rows: usize,
    bytes: usize,
}

impl Scan {
    fn new(domain: &str) -> Self {
        let mut digest = Sha256::new();
        input(&mut digest, domain.as_bytes());
        Self {
            digest,
            rows: 0,
            bytes: 0,
        }
    }

    fn rows(
        &mut self,
        db: &Connection,
        table: &str,
        sql: &str,
        mut accept: impl FnMut(&Row<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut query = db.prepare(sql).map_err(migration::sql_error)?;
        let columns = query.column_count();
        let mut rows = query.query([]).map_err(migration::sql_error)?;
        input(&mut self.digest, table.as_bytes());
        while let Some(row) = rows.next().map_err(migration::sql_error)? {
            self.rows += 1;
            if self.rows > MAX_ROWS {
                return Err(limit());
            }
            self.digest.update([1]);
            for i in 0..columns {
                match row.get_ref(i).map_err(migration::sql_error)? {
                    ValueRef::Null => self.digest.update([0]),
                    ValueRef::Integer(v) => {
                        self.digest.update([1]);
                        self.digest.update(v.to_be_bytes());
                    }
                    ValueRef::Real(v) => {
                        self.digest.update([2]);
                        self.digest.update(v.to_bits().to_be_bytes());
                    }
                    ValueRef::Text(v) | ValueRef::Blob(v) => {
                        self.digest
                            .update([if matches!(row.get_ref(i), Ok(ValueRef::Text(_))) {
                                3
                            } else {
                                4
                            }]);
                        self.bytes = self.bytes.checked_add(v.len()).ok_or_else(limit)?;
                        if v.len() > MAX_ROW_BYTES || self.bytes > MAX_DATABASE_BYTES {
                            return Err(limit());
                        }
                        input(&mut self.digest, v);
                    }
                }
            }
            accept(row)?;
        }
        self.digest.update([0]);
        Ok(())
    }
}

fn input(digest: &mut Sha256, data: &[u8]) {
    digest.update((data.len() as u64).to_be_bytes());
    digest.update(data);
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn string_at<'a>(row: &'a Row<'_>, index: usize) -> Result<&'a str> {
    row.get_ref(index)
        .and_then(|v| v.as_str().map_err(|_| rusqlite::Error::InvalidQuery))
        .map_err(migration::sql_error)
}

fn parse(raw: &str) -> Option<Value> {
    serde_json::from_str(raw).ok()
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value[*key].as_str())
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= 256
        && !id.chars().any(char::is_control)
        && redact_credentials(id) == id
}

fn safe_text(text: &str) -> String {
    redact_credentials(&text.replace('\0', ""))
}

fn bounded(value: &str, maximum: usize) -> &str {
    let mut length = value.len().min(maximum);
    while !value.is_char_boundary(length) {
        length -= 1;
    }
    &value[..length]
}

fn label(value: Option<&str>, default: &str) -> String {
    value
        .map(safe_text)
        .and_then(|name| checked_name(&name).ok().map(str::to_owned))
        .unwrap_or_else(|| default.into())
}

fn public_id(id: &str) -> String {
    if valid_id(id)
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
    {
        id.into()
    } else {
        sha(id.as_bytes())
    }
}

fn source_key(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        input(&mut digest, part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

fn redacted(value: &Value, known: bool) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter_map(|(key, value)| {
                    let normalized: String = key
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .flat_map(char::to_lowercase)
                        .collect();
                    if (normalized.contains("credential")
                        || normalized.contains("token")
                        || normalized.contains("secret")
                        || normalized.contains("password")
                        || normalized.contains("authorization")
                        || normalized.contains("authref")
                        || normalized.contains("apikey")
                        || normalized.contains("private")
                        || normalized.contains("account")
                        || normalized.contains("reasoning")
                        || normalized.contains("thinking")
                        || normalized.contains("cookie")
                        || normalized.contains("header")
                        || normalized.contains("path")
                        || normalized.contains("sessionfile")
                        || normalized.contains("sessiondir")
                        || normalized.contains("endpoint")
                        || normalized.contains("url")
                        || normalized.contains("uri")
                        || normalized.contains("command")
                        || normalized.contains("env")
                        || matches!(
                            normalized.as_str(),
                            "content"
                                | "body"
                                | "input"
                                | "args"
                                | "response"
                                | "raw"
                                | "authorization"
                                | "access"
                                | "refresh"
                                | "stderr"
                                | "stdout"
                                | "logs"
                        ))
                        || (!known
                            && !matches!(
                                normalized.as_str(),
                                "id" | "name"
                                    | "title"
                                    | "kind"
                                    | "status"
                                    | "version"
                                    | "description"
                                    | "summary"
                                    | "type"
                            ))
                    {
                        return None;
                    }
                    Some((safe_text(key), redacted(value, known)))
                })
                .collect(),
        ),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .take(2048)
                .map(|value| redacted(value, known))
                .collect(),
        ),
        Value::String(text) => Value::String(safe_text(bounded(text, 128 * 1024))),
        other => other.clone(),
    }
}

struct Builder<'a> {
    source: &'a Root,
    data: Capture,
    warnings: BTreeSet<String>,
    sessions: HashMap<String, String>,
    projects: BTreeSet<String>,
    bot_ids: BTreeSet<(String, String)>,
    run_projects: HashMap<String, String>,
    tree_ids: BTreeSet<(String, String)>,
    tree_paths: BTreeSet<PathBuf>,
    archive_bytes: usize,
    provider_ids: BTreeSet<String>,
    external: BTreeMap<String, String>,
    external_bytes: usize,
    manuscript_docs: HashMap<(String, String), Vec<String>>,
    manuscript_versions: BTreeMap<(String, String), Vec<BufferedManuscriptVersion>>,
}

impl<'a> Builder<'a> {
    fn new(source: &'a Root) -> Self {
        Self {
            source,
            data: Capture {
                plan: WorkspaceMigrationPlan {
                    source_dir_label: SOURCE_LABEL.into(),
                    source_snapshot_sha256: String::new(),
                    plan_sha256: String::new(),
                    counts: MigrationCounts {
                        projects: 0,
                        conversations: 0,
                        branches: 0,
                        bots: 0,
                        memory: 0,
                        provider_profiles: 0,
                        artifacts: 0,
                        extensions: 0,
                        permission_grants: 0,
                        schedules: 0,
                        legacy_archive: 0,
                        reauth_required: 0,
                    },
                    warnings: Vec::new(),
                    reauth_required: Vec::new(),
                    reapproval_required: Vec::new(),
                },
                projects: Vec::new(),
                sessions: Vec::new(),
                trees: Vec::new(),
                bots: Vec::new(),
                notes: Vec::new(),
                providers: Vec::new(),
                artifacts: Vec::new(),
                schedules: Vec::new(),
                archives: Vec::new(),
            },
            warnings: BTreeSet::new(),
            sessions: HashMap::new(),
            projects: BTreeSet::new(),
            bot_ids: BTreeSet::new(),
            run_projects: HashMap::new(),
            tree_ids: BTreeSet::new(),
            tree_paths: BTreeSet::new(),
            archive_bytes: 0,
            provider_ids: BTreeSet::new(),
            external: BTreeMap::new(),
            external_bytes: 0,
            manuscript_docs: HashMap::new(),
            manuscript_versions: BTreeMap::new(),
        }
    }

    fn archive(
        &mut self,
        category: &str,
        id: &str,
        reason: &str,
        raw: &str,
        value: Option<&Value>,
    ) {
        const MAX_ARCHIVE_ROW: usize = 128 * 1024;
        const MAX_ARCHIVE_BODIES: usize = 64 * 1024 * 1024;
        let known = !matches!(category, "unsupported_record" | "unsupported_metadata");
        let source_sha256 = sha(raw.as_bytes());
        let mut body = if self.archive_bytes < MAX_ARCHIVE_BODIES {
            value
                .filter(|value| known || value.is_object())
                .map_or(Value::Null, |value| redacted(value, known))
                .to_string()
        } else {
            String::new()
        };
        if body.is_empty()
            || body.len() > MAX_ARCHIVE_ROW
            || self.archive_bytes.saturating_add(body.len()) > MAX_ARCHIVE_BODIES
        {
            self.warnings.insert("Some legacy records were retained as digests because their archive bodies exceeded capture limits.".into());
            body = r#"{"retained":"source_digest"}"#.into();
        } else {
            self.archive_bytes += body.len();
        }
        self.data.archives.push(Archive {
            source_key: source_key(&["archive", category, id, reason, &source_sha256]),
            category: category.into(),
            source_id: format!("{category}:{reason}:{}", public_id(id)),
            reason: reason.into(),
            redacted_body: body,
            source_sha256,
        });
    }

    fn review(&mut self, kind: &str, key: &str, label: String) {
        self.data.plan.reapproval_required.push(ReapprovalItem {
            item_kind: kind.into(),
            item_key: source_key(&[kind, key]),
            label,
            status: "disabled_pending_approval".into(),
        });
    }

    fn note(&mut self, key: &str, project: &str, session: Option<&str>, title: &str, body: &str) {
        let body = safe_text(body);
        if body.trim().is_empty() {
            return;
        }
        self.data.notes.push(Note {
            source_key: source_key(&["note", key]),
            project: project.into(),
            session: session.map(str::to_owned),
            title: bounded(&label(Some(title), "Legacy research note"), 192).to_owned(),
            body: bounded(&body, 8192).to_owned(),
        });
    }

    fn scoped_session(&self, id: &str, project: &str) -> bool {
        self.sessions.get(id).is_some_and(|scope| scope == project)
    }

    fn grant(&mut self, key: &str, value: &Value, raw: &str) {
        self.data.plan.counts.permission_grants += 1;
        self.review(
            "permission_grant",
            key,
            "Legacy execution permission".into(),
        );
        let descriptor = json!({
            "configuration": redacted(value, true),
            "enabled": false,
            "status": "disabled_pending_approval",
        });
        self.archive(
            "permission_grant",
            key,
            "requires_reapproval",
            raw,
            Some(&descriptor),
        );
    }

    fn schedule(&mut self, key: &str, project: &str, value: &Value, raw: &str) {
        self.data.plan.counts.schedules += 1;
        self.review("schedule", key, "Legacy schedule".into());
        if let (Some(message), Some(interval), Some(next)) = (
            field(value, &["message"]),
            value["intervalSeconds"]
                .as_i64()
                .or(value["interval_seconds"].as_i64()),
            value["nextDueAt"]
                .as_i64()
                .or(value["next_due_at"].as_i64()),
        ) {
            if self.projects.contains(project)
                && !message.trim().is_empty()
                && message.len() <= 4096
                && u32::try_from(interval).is_ok()
                && interval > 0
                && next >= 0
            {
                self.data.schedules.push(Schedule {
                    source_key: source_key(&["schedule", key]),
                    project: project.into(),
                    message: safe_text(message),
                    interval_seconds: interval,
                    next_due_at: next,
                });
                return;
            }
        }
        let descriptor = json!({
            "configuration": redacted(value, true),
            "enabled": false,
            "status": "disabled_pending_approval",
        });
        self.archive(
            "schedule",
            key,
            "requires_reapproval",
            raw,
            Some(&descriptor),
        );
    }

    fn finish(mut self, main: String, connections: Option<String>) -> Capture {
        let manuscript_docs = std::mem::take(&mut self.manuscript_docs);
        for ((project, doc_id), versions) in std::mem::take(&mut self.manuscript_versions) {
            let doc_order = (!doc_id.is_empty())
                .then(|| manuscript_docs.get(&(project, doc_id)).map(Vec::as_slice))
                .flatten();
            self.data
                .artifacts
                .extend(assets::order_manuscript_versions(versions, doc_order));
        }
        let plan = &mut self.data.plan;
        plan.source_snapshot_sha256 = main;
        plan.warnings = self.warnings.into_iter().collect();
        plan.counts.projects = self.data.projects.len();
        plan.counts.conversations = self.data.sessions.len();
        plan.counts.bots = self.data.bots.len();
        plan.counts.memory = self.data.notes.len();
        plan.counts.provider_profiles = self.data.providers.len();
        plan.counts.artifacts = self.data.artifacts.len();
        plan.counts.legacy_archive = self.data.archives.len();
        plan.counts.reauth_required = plan.reauth_required.len();
        let mut digest = Sha256::new();
        input(&mut digest, b"athena-workspace-migration-plan-v1");
        input(&mut digest, plan.source_snapshot_sha256.as_bytes());
        input(&mut digest, connections.as_deref().unwrap_or("").as_bytes());
        for (key, observed) in self.external {
            input(&mut digest, key.as_bytes());
            input(&mut digest, observed.as_bytes());
        }
        plan.plan_sha256 = format!("{:x}", digest.finalize());
        self.data
    }
}

fn capture_root(db: &Connection, root: &Root) -> Result<Capture> {
    migration::inspect(db)?;
    let mut scan = Scan::new("athena-legacy-workspace-rows-v1");
    let mut builder = Builder::new(root);
    scan.rows(
        db,
        "projects",
        "SELECT id,body FROM main.projects ORDER BY id",
        |row| {
            let id = string_at(row, 0)?;
            let raw = string_at(row, 1)?;
            let value = parse(raw);
            if let Some(value) = value
                .as_ref()
                .filter(|value| value["id"] == id && valid_id(id))
            {
                builder.projects.insert(id.into());
                builder.data.projects.push(Project {
                    source_key: source_key(&["project", id]),
                    id: id.into(),
                    name: label(value["name"].as_str(), "Legacy project"),
                });
                if value["offlineAnalysis"] == true {
                    builder.grant(
                        id,
                        &json!({"capability":"offline_analysis","projectId":id}),
                        raw,
                    );
                }
                if value.get("folder").is_some()
                    || value.get("defaultProfileId").is_some()
                    || value.get("defaultModel").is_some()
                    || value.get("researchWorkflow").is_some()
                {
                    builder.archive("project_settings", id, "requires_review", raw, Some(value));
                }
            } else {
                builder.archive("project", id, "invalid_project", raw, None);
            }
            Ok(())
        },
    )?;
    scan.rows(
        db,
        "sessions",
        "SELECT id,project_id,body FROM main.sessions ORDER BY id",
        |row| {
            let id = string_at(row, 0)?;
            let project = string_at(row, 1)?;
            let raw = string_at(row, 2)?;
            let value = parse(raw);
            if let Some(value) = value.as_ref().filter(|value| {
                value["id"] == id
                    && value["projectId"] == project
                    && valid_id(id)
                    && builder.projects.contains(project)
            }) {
                builder.sessions.insert(id.into(), project.into());
                builder.data.sessions.push(Session {
                    source_key: source_key(&["session", id]),
                    id: id.into(),
                    project: project.into(),
                    name: label(value["title"].as_str(), "Legacy conversation"),
                });
                builder.tree(id, project, value, raw)?;
                if let Some(text) = value["transcript"]
                    .as_str()
                    .filter(|text| text.len() <= 1_048_576)
                {
                    builder.archive(
                        "conversation_transcript",
                        id,
                        "historical_transcript",
                        raw,
                        Some(&json!({"text":text})),
                    );
                }
                if value.get("profileId").is_some() || value.get("model").is_some() {
                    builder.archive("session_settings", id, "requires_review", raw, Some(value));
                }
            } else {
                builder.archive("conversation", id, "invalid_session_scope", raw, None);
            }
            Ok(())
        },
    )?;
    scan.rows(db, "records", "SELECT sequence,kind,id,project_id,session_id,run_id,body FROM main.records ORDER BY sequence", |row| {
        builder.record(
            string_at(row, 1)?, string_at(row, 2)?, string_at(row, 3)?,
            string_at(row, 4)?, row.get_ref(5).map_err(migration::sql_error)?.as_str_or_null().map_err(|_| migration::invalid_snapshot())?,
            string_at(row, 6)?,
        )
    })?;
    scan.rows(db, "receipts", "SELECT session_id,request_id,fingerprint,state,response FROM main.receipts ORDER BY session_id,request_id", |row| {
        let session = string_at(row, 0)?;
        let id = string_at(row, 1)?;
        let raw = string_at(row, 4)?;
        builder.archive("request_receipt", &format!("{session}:{id}"), "historical_receipt", raw, parse(raw).as_ref());
        Ok(())
    })?;
    scan.rows(
        db,
        "metadata",
        "SELECT key,body FROM main.metadata ORDER BY key",
        |row| builder.metadata(string_at(row, 0)?, string_at(row, 1)?),
    )?;
    builder.discover_trees()?;
    let connections = io::database(root, CONNECTIONS, |db| builder.connections(db))?;
    Ok(builder.finish(format!("{:x}", scan.digest.finalize()), connections))
}

#[cfg(test)]
mod tests;
