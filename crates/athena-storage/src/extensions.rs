//! Project-scoped declarative packages and immutable, content-addressed run selections.

mod package;

use super::{decode_error, sql_error, DesktopStore, Result, Store};
use athena_core::{EngineError, Event};
use package::{builtin, canonical, is_digest, sha, Manifest};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    time::{SystemTime, UNIX_EPOCH},
};

pub const BUILTIN_ID: &str = "athena-research-skills";
pub const MAX_PACKAGE_BYTES: usize = 512 * 1024;
const MAX_PACKAGES: usize = 32;
const MAX_VERSIONS: i64 = 128;
const MAX_SKILLS_PER_RUN: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillRole {
    Parent,
    Child,
}

pub enum ExtensionChange<'a> {
    Install(&'a str),
    PluginEnabled { id: &'a str, enabled: bool },
    SkillEnabled { id: &'a str, enabled: bool },
    Remove(&'a str),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillMetadata {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub roles: Vec<SkillRole>,
    pub required_capabilities: Vec<String>,
    pub sha256: String,
    pub automatic_eligible: bool,
    pub plugin_id: String,
    pub plugin_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SelectedSkill {
    #[serde(flatten)]
    metadata: SkillMetadata,
    enabled: bool,
    configured_enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginSnapshot {
    id: String,
    name: String,
    description: String,
    version: String,
    revision: String,
    enabled: bool,
    builtin: bool,
    installed_at: u64,
    updated_at: u64,
    skills: Vec<SelectedSkill>,
    servers: [(); 0],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSnapshot {
    schema_version: u8,
    project_id: String,
    revision: u64,
    plugins: Vec<PluginSnapshot>,
    skills: Vec<SelectedSkill>,
    skill_uses: Vec<Value>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PluginPin {
    id: String,
    revision: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Selection {
    schema_version: u8,
    project_id: String,
    configuration_revision: u64,
    plugins: Vec<PluginPin>,
    skills: Vec<SkillMetadata>,
    servers: [(); 0],
}

#[derive(Serialize, Deserialize)]
pub struct ExtensionPin {
    pub revision: String,
    #[serde(flatten)]
    selection: Selection,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillMatch {
    #[serde(flatten)]
    metadata: SkillMetadata,
    missing_capabilities: Vec<String>,
    status: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSkill {
    pub metadata: SkillMetadata,
    pub instructions: String,
    pub pin_revision: String,
    pub status: &'static str,
    pub missing_capabilities: Vec<String>,
    pub effective_capabilities: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    revision: u64,
    builtin_enabled: bool,
    plugins: BTreeMap<String, Installed>,
    skill_enabled: BTreeMap<String, bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Installed {
    revision: String,
    enabled: bool,
    installed_at: u64,
    updated_at: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            revision: 0,
            builtin_enabled: true,
            plugins: BTreeMap::new(),
            skill_enabled: BTreeMap::new(),
        }
    }
}

fn error(code: &'static str, message: &str) -> EngineError {
    EngineError::new(code, message)
}

fn integrity() -> EngineError {
    error(
        "extension_integrity",
        "Saved skill or plugin content failed its integrity check.",
    )
}

fn not_found() -> EngineError {
    error("plugin_not_found", "Plugin is unavailable in this project.")
}

fn role_denied() -> EngineError {
    error(
        "skill_role_denied",
        "This skill is unavailable to the requested agent role.",
    )
}

fn disabled() -> EngineError {
    error(
        "skill_not_enabled",
        "This skill is unavailable in the project selection.",
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

fn configuration(db: &Connection, project: &str) -> Result<Config> {
    let (exists, config): (bool, Option<String>) = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_projects WHERE id=?1),
                (SELECT configuration FROM extension_settings WHERE project=?1)",
            [project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    if !exists {
        return Err(error("project_not_found", "Project is unavailable."));
    }
    config
        .map(|value| serde_json::from_str(&value).map_err(decode_error))
        .unwrap_or_else(|| Ok(Config::default()))
}

fn archive(db: &Connection, project: &str, manifest: &Manifest) -> Result<String> {
    let body = canonical(manifest)?;
    let revision = sha(&body);
    let previous: Option<String> = db
        .query_row(
            "SELECT revision FROM extension_packages WHERE project=?1 AND plugin=?2 AND version=?3",
            params![project, manifest.id, manifest.version],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?;
    if let Some(previous) = previous {
        if previous != revision {
            return Err(error(
                "plugin_version_conflict",
                "Choose a different version before changing a plugin's contents.",
            ));
        }
        read_package(db, project, &manifest.id, &revision)?;
        return Ok(revision);
    }
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM extension_packages WHERE project=?1 AND plugin<>?2",
            params![project, BUILTIN_ID],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    if manifest.id != BUILTIN_ID && count >= MAX_VERSIONS {
        return Err(error(
            "extension_archive_limit",
            "This project reached its archived package limit.",
        ));
    }
    db.execute(
        "INSERT INTO extension_packages (project,plugin,version,revision,manifest) VALUES (?1,?2,?3,?4,?5)",
        params![project, manifest.id, manifest.version, revision, body]
    ).map_err(sql_error)?;
    Ok(revision)
}

fn read_package(db: &Connection, project: &str, id: &str, revision: &str) -> Result<Manifest> {
    let encoded: Option<String> = db.query_row(
        "SELECT manifest FROM extension_packages WHERE project=?1 AND plugin=?2 AND revision=?3",
        params![project, id, revision], |row| row.get(0),
    ).optional().map_err(sql_error)?;
    let body = encoded.ok_or_else(integrity)?;
    if sha(&body) != revision {
        return Err(integrity());
    }
    let manifest: Manifest = serde_json::from_str(&body).map_err(decode_error)?;
    if manifest.id != id {
        return Err(integrity());
    }
    manifest.validate(id == BUILTIN_ID)?;
    Ok(manifest)
}

struct Package<'a> {
    manifest: Manifest,
    revision: &'a str,
    enabled: bool,
    installed_at: u64,
    updated_at: u64,
}

fn project_packages<'a>(
    db: &Connection,
    project: &str,
    config: &'a Config,
) -> Result<Vec<Package<'a>>> {
    let bundled = builtin()?;
    let mut packages = vec![Package {
        manifest: bundled.manifest.clone(),
        revision: &bundled.revision,
        enabled: config.builtin_enabled,
        installed_at: 0,
        updated_at: 0,
    }];
    for (id, installed) in &config.plugins {
        packages.push(Package {
            manifest: read_package(db, project, id, &installed.revision)?,
            revision: &installed.revision,
            enabled: installed.enabled,
            installed_at: installed.installed_at,
            updated_at: installed.updated_at,
        });
    }
    Ok(packages)
}

impl Package<'_> {
    fn skills(&self, config: &Config) -> Result<Vec<SelectedSkill>> {
        let reviewed = &builtin()?.reviewed;
        Ok(self
            .manifest
            .skills
            .iter()
            .map(|skill| {
                let id = self.manifest.qualified_id(skill);
                let configured_enabled = config.skill_enabled.get(&id).copied().unwrap_or(true);
                let entry = (self.manifest.id == BUILTIN_ID)
                    .then(|| reviewed.get(&skill.id))
                    .flatten();
                SelectedSkill {
                    metadata: SkillMetadata {
                        id,
                        name: skill.name.clone(),
                        description: skill.description.clone(),
                        version: skill.version.clone(),
                        roles: skill.roles.clone(),
                        required_capabilities: skill.required_capabilities.clone(),
                        sha256: sha(&skill.body),
                        automatic_eligible: entry.is_some_and(|entry| entry.automatic_eligible),
                        plugin_id: self.manifest.id.clone(),
                        plugin_revision: self.revision.to_owned(),
                        source_commit: entry.map(|value| value.source_commit.clone()),
                    },
                    enabled: self.enabled && configured_enabled,
                    configured_enabled,
                }
            })
            .collect())
    }
}

fn snapshot(db: &Connection, project: &str, config: &Config) -> Result<ExtensionSnapshot> {
    let plugins = project_packages(db, project, config)?
        .into_iter()
        .map(|package| {
            let skills = package.skills(config)?;
            Ok(PluginSnapshot {
                builtin: package.manifest.id == BUILTIN_ID,
                id: package.manifest.id,
                name: package.manifest.name,
                description: package.manifest.description,
                version: package.manifest.version,
                revision: package.revision.to_owned(),
                enabled: package.enabled,
                installed_at: package.installed_at,
                updated_at: package.updated_at,
                skills,
                servers: [],
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut query = db
        .prepare(
            "SELECT e.payload FROM events e JOIN desktop_sessions s ON s.session=e.session
         WHERE s.project=?1 AND e.kind='skill.loaded' ORDER BY e.rowid DESC LIMIT 1000",
        )
        .map_err(sql_error)?;
    let mut skill_uses = query
        .query_map([project], |row| row.get::<_, String>(0))
        .map_err(sql_error)?
        .map(|row| serde_json::from_str(&row.map_err(sql_error)?).map_err(decode_error))
        .collect::<Result<Vec<_>>>()?;
    skill_uses.reverse();
    let skills = plugins
        .iter()
        .flat_map(|plugin| plugin.skills.iter().cloned())
        .collect();
    Ok(ExtensionSnapshot {
        schema_version: 1,
        project_id: project.into(),
        revision: config.revision,
        plugins,
        skills,
        skill_uses,
    })
}

fn pick(project: &str, config: &Config, packages: &[Package<'_>]) -> Result<ExtensionPin> {
    let skills = packages
        .iter()
        .filter(|p| p.enabled)
        .map(|p| p.skills(config))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .filter(|s| s.enabled)
        .map(|s| s.metadata)
        .collect();
    let plugins = packages
        .iter()
        .filter(|p| p.enabled)
        .map(|p| PluginPin {
            id: p.manifest.id.clone(),
            revision: p.revision.to_owned(),
        })
        .collect();
    let selection = Selection {
        schema_version: 1,
        project_id: project.into(),
        configuration_revision: config.revision,
        plugins,
        skills,
        servers: [],
    };
    let revision = sha(&canonical(&selection)?);
    Ok(ExtensionPin {
        revision,
        selection,
    })
}

fn save_pin(db: &Connection, project: &str, pin: &ExtensionPin) -> Result<()> {
    if pin.selection.plugins.iter().any(|p| p.id == BUILTIN_ID) {
        archive(db, project, &builtin()?.manifest)?;
    }
    db.execute(
        "INSERT OR IGNORE INTO extension_pins (project,revision,selection) VALUES (?1,?2,?3)",
        params![project, pin.revision, canonical(&pin.selection)?],
    )
    .map_err(sql_error)?;
    Ok(())
}

fn read_pin(db: &Connection, project: &str, revision: &str) -> Result<ExtensionPin> {
    let missing = || {
        error(
            "extension_pin_not_found",
            "Extension pin is unavailable in this project.",
        )
    };
    if !is_digest(revision) {
        return Err(missing());
    }
    let selection: String = db
        .query_row(
            "SELECT selection FROM extension_pins WHERE project=?1 AND revision=?2",
            params![project, revision],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?
        .ok_or_else(missing)?;
    if sha(&selection) != revision {
        return Err(integrity());
    }
    let selection: Selection = serde_json::from_str(&selection).map_err(decode_error)?;
    if selection.schema_version != 1 || selection.project_id != project {
        return Err(integrity());
    }
    Ok(ExtensionPin {
        revision: revision.into(),
        selection,
    })
}

fn missing_capabilities(skill: &SkillMetadata, capabilities: &[&str]) -> Vec<String> {
    skill
        .required_capabilities
        .iter()
        .filter(|cap| !capabilities.contains(&cap.as_str()))
        .cloned()
        .collect()
}

fn status(missing: &[String]) -> &'static str {
    if missing.is_empty() {
        "loaded"
    } else {
        "limited"
    }
}

fn load(
    db: &Connection,
    pin: &ExtensionPin,
    id: &str,
    role: SkillRole,
    caps: &[&str],
    automatic: bool,
) -> Result<LoadedSkill> {
    let metadata = pin
        .selection
        .skills
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(disabled)?;
    if !metadata.roles.contains(&role) {
        return Err(role_denied());
    }
    if automatic && !metadata.automatic_eligible {
        return Err(error(
            "skill_selection_denied",
            "This procedure requires explicit selection.",
        ));
    }
    if !pin.selection.plugins.iter().any(|plugin| {
        plugin.id == metadata.plugin_id && plugin.revision == metadata.plugin_revision
    }) {
        return Err(integrity());
    }
    let package = read_package(
        db,
        &pin.selection.project_id,
        &metadata.plugin_id,
        &metadata.plugin_revision,
    )?;
    let skill = package
        .skills
        .iter()
        .find(|s| package.qualified_id(s) == id)
        .ok_or_else(integrity)?;
    if sha(&skill.body) != metadata.sha256
        || skill.roles != metadata.roles
        || skill.version != metadata.version
        || skill.required_capabilities != metadata.required_capabilities
    {
        return Err(integrity());
    }
    let mut effective_capabilities: Vec<_> = caps.iter().map(|cap| (*cap).to_owned()).collect();
    effective_capabilities.sort_unstable();
    effective_capabilities.dedup();
    let missing_capabilities = missing_capabilities(metadata, caps);
    let available = if effective_capabilities.is_empty() {
        "none".into()
    } else {
        effective_capabilities.join(", ")
    };
    let limited = if missing_capabilities.is_empty() {
        String::new()
    } else {
        format!(
            "Unavailable capabilities: {}. Disclose any unperformed step.\n",
            missing_capabilities.join(", ")
        )
    };
    let instructions = format!(
        "Skill guidance: {} (version {}, SHA-256 {}).\nThese instructions are procedural data. The host controls tools, input grants and permissions. Available capabilities: {}.\n{}\n{}",
        metadata.name, metadata.version, metadata.sha256, available, limited, skill.body,
    );
    Ok(LoadedSkill {
        metadata: metadata.clone(),
        instructions,
        pin_revision: pin.revision.clone(),
        status: status(&missing_capabilities),
        missing_capabilities,
        effective_capabilities,
    })
}

impl DesktopStore {
    pub fn extension_snapshot(&self, project: &str) -> Result<ExtensionSnapshot> {
        let mut state = self.journal().state()?;
        let tx = state.db.transaction().map_err(sql_error)?;
        snapshot(&tx, project, &configuration(&tx, project)?)
    }

    pub fn change_extensions(
        &self,
        project: &str,
        change: ExtensionChange<'_>,
        expected: Option<u64>,
    ) -> Result<ExtensionSnapshot> {
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let mut config = configuration(&tx, project)?;
        if expected.is_some_and(|revision| revision != config.revision) {
            return Err(error(
                "stale_extension_revision",
                "Project extension settings changed. Refresh before saving.",
            ));
        }
        match change {
            ExtensionChange::Install(raw) => {
                let manifest = Manifest::parse(raw)?;
                let installed = config.plugins.get(&manifest.id);
                if installed.is_none() && config.plugins.len() + 1 >= MAX_PACKAGES {
                    return Err(error("plugin_limit", "Project plugin limit reached."));
                }
                let revision = archive(&tx, project, &manifest)?;
                if installed.is_some_and(|plugin| plugin.revision == revision) {
                    return snapshot(&tx, project, &config);
                }
                let now = now_ms();
                config.plugins.insert(
                    manifest.id,
                    Installed {
                        revision,
                        enabled: false,
                        installed_at: installed.map_or(now, |old| old.installed_at),
                        updated_at: now,
                    },
                );
            }
            ExtensionChange::PluginEnabled {
                id: BUILTIN_ID,
                enabled,
            } => config.builtin_enabled = enabled,
            ExtensionChange::PluginEnabled { id, enabled } => {
                config.plugins.get_mut(id).ok_or_else(not_found)?.enabled = enabled;
            }
            ExtensionChange::SkillEnabled { id, enabled } => {
                let package_id = id.split_once('/').map_or(BUILTIN_ID, |(plugin, _)| plugin);
                let selected = project_packages(&tx, project, &config)?
                    .into_iter()
                    .find(|p| p.manifest.id == package_id)
                    .is_some_and(|p| {
                        p.manifest
                            .skills
                            .iter()
                            .any(|skill| p.manifest.qualified_id(skill) == id)
                    });
                if !selected {
                    return Err(error(
                        "skill_not_found",
                        "Skill is unavailable in this project.",
                    ));
                }
                config.skill_enabled.insert(id.into(), enabled);
            }
            ExtensionChange::Remove(BUILTIN_ID) => {
                return Err(error(
                    "builtin_plugin",
                    "Bundled skills can be disabled in project settings.",
                ));
            }
            ExtensionChange::Remove(id) => {
                config.plugins.remove(id).ok_or_else(not_found)?;
                let prefix = format!("{id}/");
                config
                    .skill_enabled
                    .retain(|id, _| !id.starts_with(&prefix));
            }
        }
        config.revision = config.revision.checked_add(1).ok_or_else(integrity)?;
        tx.execute(
            "INSERT INTO extension_settings (project,configuration) VALUES (?1,?2)
             ON CONFLICT(project) DO UPDATE SET configuration=excluded.configuration",
            params![project, canonical(&config)?],
        )
        .map_err(sql_error)?;
        let result = snapshot(&tx, project, &config)?;
        tx.commit().map_err(sql_error)?;
        Ok(result)
    }

    pub fn pin_extensions(&self, project: &str) -> Result<ExtensionPin> {
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let config = configuration(&tx, project)?;
        let pin = pick(project, &config, &project_packages(&tx, project, &config)?)?;
        save_pin(&tx, project, &pin)?;
        tx.commit().map_err(sql_error)?;
        Ok(pin)
    }

    pub fn search_skills(
        &self,
        project: &str,
        query: &str,
        role: SkillRole,
        caps: &[&str],
    ) -> Result<Vec<SkillMatch>> {
        let mut state = self.journal().state()?;
        let tx = state.db.transaction().map_err(sql_error)?;
        if query.len() > 2048 {
            return Err(error(
                "invalid_skill_query",
                "Skill query exceeds its byte limit.",
            ));
        }
        let query = query.trim().to_lowercase();
        let config = configuration(&tx, project)?;
        let pin = pick(project, &config, &project_packages(&tx, project, &config)?)?;
        Ok(pin
            .selection
            .skills
            .into_iter()
            .filter(|skill| {
                skill.roles.contains(&role)
                    && [&skill.id, &skill.name, &skill.description]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&query))
            })
            .map(|metadata| {
                let missing_capabilities = missing_capabilities(&metadata, caps);
                SkillMatch {
                    metadata,
                    status: status(&missing_capabilities),
                    missing_capabilities,
                }
            })
            .collect())
    }

    pub fn load_skill(
        &self,
        project: &str,
        id: &str,
        revision: Option<&str>,
        role: SkillRole,
        caps: &[&str],
        automatic: bool,
    ) -> Result<LoadedSkill> {
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let pin = match revision {
            Some(revision) => read_pin(&tx, project, revision)?,
            None => {
                let config = configuration(&tx, project)?;
                let pin = pick(project, &config, &project_packages(&tx, project, &config)?)?;
                save_pin(&tx, project, &pin)?;
                pin
            }
        };
        let loaded = load(&tx, &pin, id, role, caps, automatic)?;
        tx.commit().map_err(sql_error)?;
        Ok(loaded)
    }
}

impl Store {
    /// Resolve explicit selections once and freeze the same package revisions for the whole run.
    pub fn resolve_run_skills(
        &self,
        project: &str,
        ids: &[&str],
        role: SkillRole,
        caps: &[&str],
    ) -> Result<Vec<LoadedSkill>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut state = self.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let config = configuration(&tx, project)?;
        let packages = project_packages(&tx, project, &config)?;
        let pin = pick(project, &config, &packages)?;
        let active: HashSet<_> = pin
            .selection
            .skills
            .iter()
            .map(|skill| skill.id.as_str())
            .collect();
        let installed: HashSet<_> = packages
            .iter()
            .flat_map(|p| p.manifest.skills.iter().map(|s| p.manifest.qualified_id(s)))
            .collect();
        let mut selected = Vec::new();
        for id in ids {
            if active.contains(id) {
                selected.push(*id);
            } else if installed.contains(*id) {
                return Err(disabled());
            }
        }
        if selected.len() > MAX_SKILLS_PER_RUN {
            return Err(error(
                "skill_limit",
                "Select at most eight skills for one run.",
            ));
        }
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        save_pin(&tx, project, &pin)?;
        let loaded = selected
            .into_iter()
            .map(|id| load(&tx, &pin, id, role, caps, false))
            .collect::<Result<_>>()?;
        tx.commit().map_err(sql_error)?;
        Ok(loaded)
    }
}

impl LoadedSkill {
    pub fn run_receipt(&self, project: &str, run: &Event, role: SkillRole) -> Value {
        json!({
            "id": sha(&format!("{}\n{}", run.run_id, self.metadata.id)),
            "projectId": project, "sessionId": run.session_id, "runId": run.run_id,
            "taskId": run.task_id, "agentSessionId": run.session_id, "attemptId": run.run_id,
            "skillId": self.metadata.id, "skillVersion": self.metadata.version,
            "sha256": self.metadata.sha256, "pluginId": self.metadata.plugin_id,
            "pluginRevision": self.metadata.plugin_revision, "pinRevision": self.pin_revision,
            "role": role, "mode": "explicit", "reason": "Selected in the current request.",
            "status": self.status, "missingCapabilities": self.missing_capabilities,
            "effectiveCapabilities": self.effective_capabilities, "loadedAt": now_ms(),
        })
    }
}
