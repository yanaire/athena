use athena_core::EngineError;
use athena_storage::{migration, DesktopStore};
use clap::Subcommand;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum MigrationCommand {
    /// Preview a legacy workspace import and report its approval hash.
    PlanWorkspace {
        #[arg(long)]
        source_dir: PathBuf,
    },
    /// Import the reviewed workspace into the native database and retain a backup.
    ImportWorkspace {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        source_dir: PathBuf,
        #[arg(long)]
        backup_dir: PathBuf,
        #[arg(long)]
        plan_sha256: String,
        #[arg(long)]
        approve: bool,
    },
    /// Verify a recorded workspace import and its backup.
    VerifyWorkspace {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        migration_id: String,
    },
    /// Remove an eligible workspace import while retaining the backup.
    RollbackWorkspace {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        migration_id: String,
        #[arg(long)]
        approve: bool,
    },
    /// Import one selected legacy analysis result. Supply its original downloaded bytes on stdin.
    ImportArtifact {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        snapshot: PathBuf,
        #[arg(long)]
        snapshot_sha256: String,
        #[arg(long)]
        source_project: String,
        #[arg(long)]
        artifact_id: String,
        #[arg(long)]
        approve: bool,
    },
    /// Remove all imported editions from a still-unused isolated import project.
    UndoArtifactProject {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        snapshot_sha256: String,
        #[arg(long)]
        source_project: String,
        #[arg(long)]
        approve: bool,
    },
    /// Copy committed legacy workspace records into a fresh standalone database.
    Snapshot {
        /// Existing legacy workspace.sqlite.
        #[arg(long)]
        source: PathBuf,
        /// New file in a private staging directory.
        #[arg(long)]
        destination: PathBuf,
    },
    /// Import an explicitly selected Pi v3 JSONL backup from stdin into the project's private store.
    ImportPiTree {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        sha256: String,
    },
    /// Project a verified private Pi backup as read-only native branch conversations.
    ImportPiArchive {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        source_session_id: String,
        #[arg(long)]
        sha256: String,
        /// Explicitly opt in to creating displayable native archive conversations.
        #[arg(long)]
        approve: bool,
    },
    /// Start a writable conversation from the approved public text of a complete Pi branch.
    ContinuePiArchive {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        sha256: String,
        /// Allow the chosen native model to receive the archived dialogue on subsequent turns.
        #[arg(long)]
        approve: bool,
    },
    /// Remove an unused continuation. Keeps the archived branch and private backup.
    UndoPiContinuation {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        approve: bool,
    },
    /// Read one page from an imported Pi archive branch in its own project.
    ReadPiArchive {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        session_id: String,
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long, default_value_t = 128)]
        limit: usize,
    },
    /// Restore the exact Pi v3 session backup to a fresh file in a private directory.
    RestorePiTree {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        destination: PathBuf,
    },
    /// Verify the backing database against the SHA-256 in its snapshot receipt.
    Validate {
        #[arg(long)]
        snapshot: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Report project, session and record counts for a verified private snapshot.
    Plan {
        #[arg(long)]
        snapshot: PathBuf,
        #[arg(long)]
        sha256: String,
    },
}

pub fn execute(command: MigrationCommand) -> Result<(), EngineError> {
    let receipt = match command {
        MigrationCommand::PlanWorkspace { source_dir } => {
            let plan = migration::plan_workspace_migration(&source_dir)?;
            return super::write_json(&plan);
        }
        MigrationCommand::ImportWorkspace {
            db,
            source_dir,
            backup_dir,
            plan_sha256,
            approve,
        } => {
            require_workspace_approval(approve)?;
            require_separate_destination(&source_dir, &db)?;
            let store = DesktopStore::open(&db, None)?;
            let receipt = migration::execute_workspace_migration(
                &store,
                &source_dir,
                &backup_dir,
                &plan_sha256,
                approve,
            )?;
            return super::write_json(&receipt);
        }
        MigrationCommand::VerifyWorkspace { db, migration_id } => {
            let store = DesktopStore::open_existing(&db)?;
            let receipt = migration::verify_workspace_migration(&store, &migration_id)?;
            return super::write_json(&receipt);
        }
        MigrationCommand::RollbackWorkspace {
            db,
            migration_id,
            approve,
        } => {
            require_workspace_approval(approve)?;
            let store = DesktopStore::open_existing(&db)?;
            let receipt = migration::rollback_workspace_migration(&store, &migration_id, approve)?;
            return super::write_json(&receipt);
        }
        MigrationCommand::ImportArtifact {
            db,
            snapshot,
            snapshot_sha256,
            source_project,
            artifact_id,
            approve,
        } => {
            if !approve {
                return Err(EngineError::new(
                    "legacy_import_approval_required",
                    "Approve importing the selected legacy result.",
                ));
            }
            return super::write_json(&DesktopStore::open(&db, None)?.import_legacy_artifact(
                &snapshot,
                &snapshot_sha256,
                &source_project,
                &artifact_id,
                std::io::stdin().lock(),
            )?);
        }
        MigrationCommand::UndoArtifactProject {
            db,
            snapshot_sha256,
            source_project,
            approve,
        } => {
            if !approve {
                return Err(EngineError::new(
                    "legacy_import_approval_required",
                    "Approve removing the unused imported project and its imported editions.",
                ));
            }
            let project = DesktopStore::open_existing(&db)?
                .undo_legacy_artifact_project(&source_project, &snapshot_sha256)?;
            return super::write_json(&serde_json::json!({"removedProject":project}));
        }
        MigrationCommand::ImportPiTree {
            db,
            project,
            sha256,
        } => {
            return super::write_json(&DesktopStore::open(&db, None)?.import_pi_tree(
                &project,
                &sha256,
                std::io::stdin().lock(),
            )?);
        }
        MigrationCommand::ImportPiArchive {
            db,
            project,
            source_session_id,
            sha256,
            approve,
        } => {
            if !approve {
                return Err(EngineError::new(
                    "pi_archive_approval_required",
                    "Explicitly approve the Pi archive projection before importing it.",
                ));
            }
            return super::write_json(&DesktopStore::open_existing(&db)?.import_pi_archive(
                &project,
                &source_session_id,
                &sha256,
            )?);
        }
        MigrationCommand::ContinuePiArchive {
            db,
            project,
            session_id,
            sha256,
            approve,
        } => {
            if !approve {
                return Err(EngineError::new(
                    "pi_continuation_approval_required",
                    "Approve use of the archived public dialogue as context for the chosen model.",
                ));
            }
            return super::write_json(&DesktopStore::open_existing(&db)?.continue_pi_archive(
                &project,
                &session_id,
                &sha256,
            )?);
        }
        MigrationCommand::UndoPiContinuation {
            db,
            project,
            session_id,
            sha256,
            approve,
        } => {
            if !approve {
                return Err(EngineError::new(
                    "pi_continuation_approval_required",
                    "Approve removing the unused continuation.",
                ));
            }
            DesktopStore::open_existing(&db)?.undo_pi_continuation(
                &project,
                &session_id,
                &sha256,
            )?;
            return super::write_json(
                &serde_json::json!({"project":project,"removedSession":session_id,"sourceSha256":sha256}),
            );
        }
        MigrationCommand::ReadPiArchive {
            db,
            project,
            session_id,
            after,
            limit,
        } => {
            return super::write_json(&DesktopStore::open_existing(&db)?.read_pi_archive(
                &project,
                &session_id,
                after,
                limit,
            )?);
        }
        MigrationCommand::RestorePiTree {
            db,
            project,
            session_id,
            sha256,
            destination,
        } => {
            return super::write_json(&DesktopStore::open(&db, None)?.restore_pi_tree(
                &project,
                &session_id,
                &sha256,
                &destination,
            )?);
        }
        MigrationCommand::Snapshot {
            source,
            destination,
        } => migration::snapshot(&source, &destination)?,
        MigrationCommand::Validate { snapshot, sha256 } => migration::validate(&snapshot, &sha256)?,
        MigrationCommand::Plan { snapshot, sha256 } => {
            return super::write_json(&migration::plan(&snapshot, &sha256)?);
        }
    };
    super::write_json(&receipt)
}

fn require_workspace_approval(approved: bool) -> Result<(), EngineError> {
    if approved {
        Ok(())
    } else {
        Err(EngineError::new(
            "migration_approval_required",
            "Explicitly approve the workspace change with --approve.",
        ))
    }
}

fn require_separate_destination(source: &Path, db: &Path) -> Result<(), EngineError> {
    let source = source.canonicalize().map_err(|_| {
        EngineError::new(
            "legacy_workspace_path",
            "The legacy workspace is unavailable.",
        )
    })?;
    let error = || {
        EngineError::new(
            "migration_destination_path",
            "Choose a native database outside the legacy workspace.",
        )
    };
    let db = std::path::absolute(db).map_err(|_| error())?;
    // Check before opening the store, which can create the database and its parent.
    let ancestor = db
        .ancestors()
        .skip(1)
        .find_map(|path| path.canonicalize().ok())
        .ok_or_else(error)?;
    if ancestor.starts_with(source) {
        return Err(error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_changes_require_approval_before_opening_the_database() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("native.sqlite");
        let import = execute(MigrationCommand::ImportWorkspace {
            db: db.clone(),
            source_dir: root.path().join("source"),
            backup_dir: root.path().join("backups"),
            plan_sha256: "0".repeat(64),
            approve: false,
        });
        let rollback = execute(MigrationCommand::RollbackWorkspace {
            db: db.clone(),
            migration_id: "missing".to_owned(),
            approve: false,
        });
        for result in [import, rollback] {
            assert_eq!(result.unwrap_err().code, "migration_approval_required");
        }
        assert!(!db.exists());
    }

    #[test]
    fn import_does_not_initialize_a_destination_inside_the_source() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("native");
        let error = execute(MigrationCommand::ImportWorkspace {
            db: destination.join("native.sqlite"),
            source_dir: root.path().to_owned(),
            backup_dir: root.path().join("backups"),
            plan_sha256: "0".repeat(64),
            approve: true,
        })
        .unwrap_err();
        assert_eq!(error.code, "migration_destination_path");
        assert!(!destination.exists());
    }
}
