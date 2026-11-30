//! CLI entry point for evidence-bound paper writing stages.
use athena_core::EngineError;
use athena_providers::Ollama;
use athena_research::writing::{self, Input};
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use clap::Subcommand;
use std::{path::PathBuf, time::Duration};

#[derive(Subcommand)]
pub(super) enum PaperCommand {
    /// Export an exact reviewed model draft with its disposition and measured evidence.
    ExportDraft {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        receipt_edition: String,
        #[arg(long)]
        output_dir: PathBuf,
        /// Explicitly run the configured offline compiler on the generated source.
        #[arg(long)]
        compile: bool,
    },
    /// Publish the verified manuscript file set as immutable project editions.
    PublishDraft {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        receipt_edition: String,
        #[arg(long)]
        sha256: String,
        /// Run the configured offline PDF compiler.
        #[arg(long)]
        compile: bool,
    },
    /// Compare one pinned citation to its registered Crossref record.
    VerifyCitation {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        source_edition: String,
        #[arg(long)]
        doi: String,
    },
    /// Run outline, evidence index, draft, refinement and independent review.
    Write {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        plan_version: u64,
        #[arg(long)]
        title: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        planner: String,
        #[arg(long)]
        writer: String,
        #[arg(long)]
        reviewer: String,
        /// Separate worker to choose a plot of the frozen experiment values.
        #[arg(long)]
        plotter: Option<String>,
        /// After a rejected review, run one revision and a fresh independent review on the same evidence.
        #[arg(long)]
        revise_on_rejection: bool,
        /// Pinned discovery or text evidence edition in name@version form.
        #[arg(long)]
        source_edition: Vec<String>,
        #[arg(long, default_value_t = 300)]
        timeout_seconds: u64,
    },
}

fn reference(value: &str) -> Result<(&str, u64), EngineError> {
    value
        .rsplit_once('@')
        .and_then(|(name, version)| {
            let version = version.parse().ok()?;
            (!name.is_empty() && version > 0).then_some((name, version))
        })
        .ok_or_else(|| EngineError::new("invalid_edition", "Use a name@version source edition."))
}

pub(super) async fn execute(
    command: PaperCommand,
    endpoint: Option<&str>,
) -> Result<(), EngineError> {
    match command {
        PaperCommand::ExportDraft {
            db,
            project,
            receipt_edition,
            output_dir,
            compile,
        } => {
            let (name, version) = reference(&receipt_edition)?;
            let store = DesktopStore::open(&db, None)?;
            super::write_json(&writing::export::render(
                &store,
                &project,
                name,
                version,
                &output_dir,
                compile,
            )?)
        }
        PaperCommand::PublishDraft {
            db,
            project,
            receipt_edition,
            sha256,
            compile,
        } => {
            let (name, version) = reference(&receipt_edition)?;
            let store = DesktopStore::open(&db, None)?;
            let decision = athena_research::emg::Pin {
                name: name.into(),
                version,
                sha256,
            };
            super::write_json(&writing::export::publish_bundle(
                &store, &project, &decision, compile,
            )?)
        }
        PaperCommand::VerifyCitation {
            db,
            project,
            source_edition,
            doi,
        } => {
            let (name, version) = reference(&source_edition)?;
            let store = DesktopStore::open(&db, None)?;
            let receipt =
                athena_research::citations::verify(&store, &project, name, version, &doi).await?;
            super::write_json(&receipt)
        }
        PaperCommand::Write {
            db,
            project,
            plan_version,
            title,
            model,
            planner,
            writer,
            reviewer,
            plotter,
            source_edition,
            timeout_seconds,
            revise_on_rejection,
        } => {
            let sources = source_edition
                .iter()
                .map(|value| reference(value))
                .collect::<Result<Vec<_>, _>>()?;
            let store = DesktopStore::open(&db, None)?;
            let provider = Ollama::new(endpoint.unwrap_or("http://127.0.0.1:11434"))?;
            let cancel = CancellationToken::new();
            let signal_cancel = cancel.clone();
            let signal = tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    signal_cancel.cancel();
                }
            });
            let outcome = writing::orchestrate(
                &store,
                &provider,
                Input {
                    project: &project,
                    plan_version,
                    title: &title,
                    model: &model,
                    planner: &planner,
                    writer: &writer,
                    reviewer: &reviewer,
                    plotter: plotter.as_deref(),
                    sources: &sources,
                    timeout: Duration::from_secs(timeout_seconds),
                    revise_on_rejection,
                },
                cancel,
            )
            .await;
            signal.abort();
            super::write_json(&outcome?)
        }
    }
}
