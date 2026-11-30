use athena_core::EngineError;
use athena_storage::{
    extensions::{ExtensionChange, SkillRole, MAX_PACKAGE_BYTES},
    DesktopStore,
};
use clap::{Args, Subcommand, ValueEnum};
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Args)]
pub struct Scope {
    /// Existing Athena Core desktop database.
    #[arg(long)]
    db: PathBuf,
    #[arg(long)]
    project: String,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Role {
    Parent,
    Child,
}

impl From<Role> for SkillRole {
    fn from(role: Role) -> Self {
        match role {
            Role::Parent => Self::Parent,
            Role::Child => Self::Child,
        }
    }
}

// These represent the CLI's pinned edition read and named literature search entry points.
const CAPABILITIES: &[&str] = &["read", "read_file", "literature.search"];

#[derive(Subcommand)]
pub enum ExtensionCommand {
    /// Show all packages, skill settings and recent run receipts for this project.
    List {
        #[command(flatten)]
        scope: Scope,
    },
    /// Import a declarative JSON manifest. Installed packages start disabled.
    Install {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    /// Approve the installed package for future runs in this project.
    Enable {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    /// Disable a package for future runs.
    Disable {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    /// Remove a custom package from current settings and retain historical pins.
    Remove {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    /// Set a single skill's project selection.
    SetSkill {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        skill: String,
        #[arg(long, action = clap::ArgAction::Set)]
        enabled: bool,
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    /// Freeze the project's active skill and package revisions.
    Pin {
        #[command(flatten)]
        scope: Scope,
    },
    /// Search active skills for an agent role and report missing CLI capabilities.
    Search {
        #[command(flatten)]
        scope: Scope,
        #[arg(long, default_value = "")]
        query: String,
        #[arg(long, value_enum, default_value = "parent")]
        role: Role,
    },
    /// Load an active procedure or inspect one from a historical project pin.
    Load {
        #[command(flatten)]
        scope: Scope,
        #[arg(long)]
        skill: String,
        #[arg(long, value_enum, default_value = "parent")]
        role: Role,
        #[arg(long)]
        pin: Option<String>,
        #[arg(long)]
        automatic: bool,
    },
}

impl Scope {
    fn open(&self) -> Result<DesktopStore, EngineError> {
        DesktopStore::open_existing(&self.db)
    }

    fn change(
        &self,
        action: ExtensionChange<'_>,
        expected: Option<u64>,
    ) -> Result<(), EngineError> {
        super::write_json(
            &self
                .open()?
                .change_extensions(&self.project, action, expected)?,
        )
    }
}

pub fn execute(command: ExtensionCommand) -> Result<(), EngineError> {
    match command {
        ExtensionCommand::List { scope } => {
            super::write_json(&scope.open()?.extension_snapshot(&scope.project)?)
        }
        ExtensionCommand::Install {
            scope,
            manifest,
            expected_revision,
        } => {
            let unreadable = |_| {
                EngineError::new(
                    "invalid_extension",
                    "Could not read the selected manifest as UTF-8.",
                )
            };
            let mut raw = String::new();
            File::open(manifest)
                .map_err(unreadable)?
                .take(MAX_PACKAGE_BYTES as u64 + 1)
                .read_to_string(&mut raw)
                .map_err(unreadable)?;
            scope.change(ExtensionChange::Install(&raw), expected_revision)
        }
        ExtensionCommand::Enable {
            scope,
            plugin,
            expected_revision,
        } => scope.change(
            ExtensionChange::PluginEnabled {
                id: &plugin,
                enabled: true,
            },
            expected_revision,
        ),
        ExtensionCommand::Disable {
            scope,
            plugin,
            expected_revision,
        } => scope.change(
            ExtensionChange::PluginEnabled {
                id: &plugin,
                enabled: false,
            },
            expected_revision,
        ),
        ExtensionCommand::Remove {
            scope,
            plugin,
            expected_revision,
        } => scope.change(ExtensionChange::Remove(&plugin), expected_revision),
        ExtensionCommand::SetSkill {
            scope,
            skill,
            enabled,
            expected_revision,
        } => scope.change(
            ExtensionChange::SkillEnabled {
                id: &skill,
                enabled,
            },
            expected_revision,
        ),
        ExtensionCommand::Pin { scope } => {
            super::write_json(&scope.open()?.pin_extensions(&scope.project)?)
        }
        ExtensionCommand::Search { scope, query, role } => super::write_json(
            &scope
                .open()?
                .search_skills(&scope.project, &query, role.into(), CAPABILITIES)?,
        ),
        ExtensionCommand::Load {
            scope,
            skill,
            role,
            pin,
            automatic,
        } => super::write_json(&scope.open()?.load_skill(
            &scope.project,
            &skill,
            pin.as_deref(),
            role.into(),
            CAPABILITIES,
            automatic,
        )?),
    }
}
