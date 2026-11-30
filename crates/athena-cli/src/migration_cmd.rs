use athena_core::EngineError;
use athena_storage::migration;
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
        MigrationCommand::Snapshot {
            source,
            destination,
        } => migration::snapshot(&source, &destination)?,
        MigrationCommand::Validate { snapshot, sha256 } => migration::validate(&snapshot, &sha256)?,
    };
    super::write_json(&receipt)
}
