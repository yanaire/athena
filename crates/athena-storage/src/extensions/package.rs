use super::{error, Result, SkillRole, BUILTIN_ID, MAX_PACKAGE_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

const CATALOG: &str = include_str!("../../../../skills/catalog.json");
const CATALOG_SHA: &str = "404f09cd98b20e9790a7dc3d9dbd1e34e5987e5c05f5c2ffdd38e411b2f763aa";
const CATALOG_COMMIT: &str = "987e61d8b922c609b0fda3794a06f835c9b36530";
const MAX_SKILL_BYTES: usize = 64 * 1024;
const KNOWN_CAPABILITIES: &[&str] = &[
    "read",
    "read_file",
    "run_command",
    "spawn_agent",
    "wait_for_agents",
    "plot.export",
    "literature.search",
    "knowledge.promote",
    "descriptive_stats",
];

macro_rules! bodies {
    ($($id:literal),+ $(,)?) => {
        [$((concat!($id, "/SKILL.md"), include_str!(concat!("../../../../skills/", $id, "/SKILL.md")))),+]
    }
}

const BODIES: [(&str, &str); 12] = bodies!(
    "athena-research-intake",
    "athena-plan-and-delegate",
    "athena-source-provenance",
    "athena-units-and-dimensions",
    "athena-data-quality",
    "athena-reproducible-computation",
    "athena-statistical-analysis",
    "athena-scientific-figure",
    "athena-literature-search",
    "athena-research-writing",
    "athena-independent-review",
    "athena-knowledge-promotion",
);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    pub schema_version: u8,
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default)]
    pub skills: Vec<Skill>,
    #[serde(default)]
    mcp_servers: Vec<Value>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub body: String,
    pub roles: Vec<SkillRole>,
    pub required_capabilities: Vec<String>,
}

#[derive(Clone)]
pub(super) struct Reviewed {
    pub source_commit: String,
    pub automatic_eligible: bool,
}

pub(super) struct Builtin {
    pub manifest: Manifest,
    pub revision: String,
    pub reviewed: BTreeMap<String, Reviewed>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    schema_version: u8,
    id: String,
    name: String,
    description: String,
    version: String,
    skills: Vec<CatalogSkill>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogSkill {
    id: String,
    name: String,
    description: String,
    version: String,
    path: String,
    sha256: String,
    source_commit: String,
    roles: Vec<SkillRole>,
    required_capabilities: Vec<String>,
    automatic_eligible: bool,
}

pub(super) fn sha(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub(super) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn canonical(value: &impl Serialize) -> Result<String> {
    let mut value = serde_json::to_value(value).map_err(super::decode_error)?;
    value.sort_all_objects();
    serde_json::to_string(&value).map_err(super::decode_error)
}

pub(super) fn valid_id(value: &str) -> bool {
    value.len() <= 64
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.contains('\0')
}

fn valid_version(value: &str) -> bool {
    let (base, suffix) = value
        .split_once('-')
        .map_or((value, None), |(a, b)| (a, Some(b)));
    let parts: Vec<_> = base.split('.').collect();
    value.len() <= 64
        && parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        && suffix.is_none_or(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        })
}

impl Manifest {
    pub fn parse(input: &str) -> Result<Self> {
        if input.len() > MAX_PACKAGE_BYTES {
            return Err(error(
                "invalid_extension",
                "Plugin package exceeds its byte limit.",
            ));
        }
        let manifest: Self = serde_json::from_str(input).map_err(|_| {
            error("invalid_extension", "Expected a declarative skill manifest with inline bodies and no scripts, hooks or external files.")
        })?;
        manifest.validate(false)?;
        Ok(manifest)
    }

    pub fn validate(&self, builtin: bool) -> Result<()> {
        if self.schema_version != 1
            || !valid_id(&self.id)
            || !valid_version(&self.version)
            || !valid_text(&self.name, 128)
            || !valid_text(&self.description, 2048)
        {
            return Err(error(
                "invalid_extension",
                "Invalid plugin manifest metadata.",
            ));
        }
        if !builtin && self.id.starts_with("athena-") {
            return Err(error(
                "reserved_plugin",
                "The athena- plugin namespace is reserved.",
            ));
        }
        if !self.mcp_servers.is_empty() {
            return Err(error(
                "extension_mcp_unavailable",
                "External MCP servers cannot be installed in this native host.",
            ));
        }
        if self.skills.is_empty()
            || self.skills.len() > 32
            || canonical(self)?.len() > MAX_PACKAGE_BYTES
        {
            return Err(error(
                "invalid_extension",
                "Expected a bounded set of inline skills.",
            ));
        }
        let mut skills = HashSet::new();
        for skill in &self.skills {
            if !valid_id(&skill.id)
                || !skills.insert(&skill.id)
                || !valid_text(&skill.name, 128)
                || !valid_text(&skill.description, 2048)
                || !valid_text(&skill.version, 64)
                || !valid_text(&skill.body, MAX_SKILL_BYTES)
                || skill.roles.is_empty()
                || skill.roles.len() > 2
                || skill.roles.len() == 2 && skill.roles[0] == skill.roles[1]
            {
                return Err(error(
                    "invalid_extension",
                    "Invalid or duplicate skill metadata.",
                ));
            }
            let capabilities: HashSet<_> = skill.required_capabilities.iter().collect();
            if capabilities.len() != skill.required_capabilities.len() || capabilities.len() > 32 {
                return Err(error(
                    "invalid_extension",
                    "Duplicate or excessive skill capabilities.",
                ));
            }
            if capabilities
                .iter()
                .any(|capability| !KNOWN_CAPABILITIES.contains(&capability.as_str()))
            {
                return Err(error(
                    "unknown_skill_dependency",
                    "A skill requires an unknown native capability.",
                ));
            }
        }
        Ok(())
    }

    pub fn qualified_id(&self, skill: &Skill) -> String {
        if self.id == BUILTIN_ID {
            skill.id.clone()
        } else {
            format!("{}/{}", self.id, skill.id)
        }
    }
}

pub(super) fn builtin() -> Result<&'static Builtin> {
    static CACHED: OnceLock<Result<Builtin>> = OnceLock::new();
    CACHED
        .get_or_init(load_builtin)
        .as_ref()
        .map_err(Clone::clone)
}

fn load_builtin() -> Result<Builtin> {
    let invalid = || {
        error(
            "catalog_invalid",
            "The bundled skill catalog or a reviewed body failed its integrity check.",
        )
    };
    if sha(CATALOG) != CATALOG_SHA {
        return Err(invalid());
    }
    let catalog: Catalog = serde_json::from_str(CATALOG).map_err(|_| invalid())?;
    if catalog.id != BUILTIN_ID || catalog.skills.len() != BODIES.len() {
        return Err(invalid());
    }
    let mut reviewed = BTreeMap::new();
    let skills = catalog
        .skills
        .into_iter()
        .map(|entry| {
            let (_, body) = BODIES
                .iter()
                .find(|(path, _)| *path == entry.path)
                .ok_or_else(invalid)?;
            if !valid_id(&entry.id)
                || entry.path != format!("{}/SKILL.md", entry.id)
                || entry.source_commit != CATALOG_COMMIT
                || sha(body) != entry.sha256
                || !body.starts_with(&format!("---\nname: {}\n", entry.id))
                || !body.contains("\n---\n")
            {
                return Err(invalid());
            }
            reviewed.insert(
                entry.id.clone(),
                Reviewed {
                    source_commit: entry.source_commit,
                    automatic_eligible: entry.automatic_eligible,
                },
            );
            Ok(Skill {
                id: entry.id,
                name: entry.name,
                description: entry.description,
                version: entry.version,
                roles: entry.roles,
                required_capabilities: entry.required_capabilities,
                body: (*body).to_owned(),
            })
        })
        .collect::<Result<_>>()?;
    let manifest = Manifest {
        schema_version: catalog.schema_version,
        id: catalog.id,
        name: catalog.name,
        description: catalog.description,
        version: catalog.version,
        skills,
        mcp_servers: Vec::new(),
    };
    manifest.validate(true)?;
    let revision = sha(&canonical(&manifest)?);
    Ok(Builtin {
        manifest,
        revision,
        reviewed,
    })
}
