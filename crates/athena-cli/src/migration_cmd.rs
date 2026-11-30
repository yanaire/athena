use athena_core::EngineError;
use athena_storage::{migration, DesktopStore};
use clap::Subcommand;
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum MigrationCommand {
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
}

pub fn execute(command: MigrationCommand) -> Result<(), EngineError> {
    let receipt = match command {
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
    };
    super::write_json(&receipt)
}
