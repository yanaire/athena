//! Research commands operate on the same native projects and immutable editions as the desktop.
use athena_core::EngineError;
use athena_research::discovery::{self, Credentials, Search};
use athena_research::trial::{self, PlanInput};
use athena_storage::DesktopStore;
use clap::Subcommand;
use std::{io::Write, path::PathBuf};
use uuid::Uuid;

#[path = "mission_cmd.rs"]
mod mission_cmd;

#[derive(Subcommand)]
pub enum ResearchCommand {
    /// Propose and advance an operator-approved bounded numeric mission.
    Mission {
        #[command(subcommand)]
        command: mission_cmd::MissionCommand,
    },
    /// Analyze an explicitly supplied condition,time_s,amplitude_mv CSV from stdin.
    AnalyzeEmg {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long, value_parser = ["synthetic","measured"])]
        provenance: String,
    },
    /// Freeze one measured condition, its raw dataset and a user-specified RMS hypothesis from JSON stdin.
    PlanEmg {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        model: String,
    },
    /// Create a project and return its persistent identifier.
    Project {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        name: String,
    },
    /// Search a named source (Unpaywall accepts a DOI). Publish the metadata in this project.
    Search {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long,value_parser=["crossref","openalex","semantic-scholar","arxiv","pubmed","europe-pmc","unpaywall"])]
        source: String,
        #[arg(long)]
        query: String,
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Contact sent exclusively to Unpaywall.
        #[arg(long)]
        contact: Option<String>,
        /// Send an explicitly selected environment variable only to this source.
        #[arg(long)]
        key_env: Option<String>,
    },
    /// Export a verified method as a declarative skill manifest.
    Method {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        plan_version: u64,
    },
    /// Project the registered experiment and its actual attempts and knowledge decisions.
    Board {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        plan_version: u64,
    },
    /// Record a knowledge decision against frozen evidence. Convention requires a human rationale.
    Book {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        plan_version: u64,
        #[arg(long,value_parser=["observation","verified","convention"])]
        level: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Freeze a numeric experiment and its worker/reviewer profile revisions. Reads PlanInput JSON from stdin.
    Plan {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
    },
    /// Run (or resume) the worker and a blinded reviewer on the frozen input.
    Reproduce {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        plan_version: u64,
    },
    /// Compile a reproducibility report for an already executed paired experiment.
    Manuscript {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        plan_version: u64,
        #[arg(long)]
        source_edition: Vec<String>,
        #[arg(long)]
        output_parent: PathBuf,
        #[arg(long)]
        compile: bool,
    },
    /// Merge one or more pinned discovery editions into BibTeX; pass name@version.
    Bibliography {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long, required = true)]
        edition: Vec<String>,
    },
    /// Verify the saved digest and export one edition to a new local file.
    Export {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long)]
        edition: String,
        #[arg(long)]
        output: PathBuf,
    },
}
fn reference(value: &str) -> Result<(&str, u64), EngineError> {
    value
        .rsplit_once('@')
        .and_then(|(name, v)| Some((name, v.parse().ok()?)))
        .filter(|(n, v)| !n.is_empty() && *v > 0)
        .ok_or_else(|| {
            EngineError::new(
                "invalid_edition",
                "Use a name@version publication reference.",
            )
        })
}
pub async fn execute(command: ResearchCommand, endpoint: Option<&str>) -> Result<(), EngineError> {
    match command {
        ResearchCommand::Mission { command } => mission_cmd::execute(command, endpoint).await,
        ResearchCommand::Method {
            db,
            project,
            plan_version,
        } => super::write_json(&trial::method_package(
            &DesktopStore::open(&db, None)?,
            &project,
            plan_version,
        )?),
        ResearchCommand::Board {
            db,
            project,
            plan_version,
        } => super::write_json(&trial::board(
            &DesktopStore::open(&db, None)?,
            &project,
            plan_version,
        )?),
        ResearchCommand::Book {
            db,
            project,
            plan_version,
            level,
            note,
        } => {
            use athena_storage::book::BookLevel;
            let level = match level.as_str() {
                "observation" => BookLevel::Observation,
                "verified" => BookLevel::Verified,
                "convention" => BookLevel::Convention,
                _ => {
                    return Err(EngineError::new(
                        "invalid_level",
                        "Unknown knowledge level.",
                    ))
                }
            };
            super::write_json(&trial::record_book(
                &DesktopStore::open(&db, None)?,
                &project,
                plan_version,
                level,
                &note,
            )?)
        }
        ResearchCommand::Project { db, name } => {
            let store = DesktopStore::open(&db, None)?;
            super::write_json(&store.create_project(&Uuid::new_v4().to_string(), &name)?)
        }
        ResearchCommand::Search {
            db,
            project,
            source,
            query,
            limit,
            contact,
            key_env,
        } => {
            let store = DesktopStore::open(&db, None)?;
            store.require_project(&project)?;
            if key_env.is_some() && !matches!(source.as_str(), "openalex" | "semantic-scholar") {
                return Err(EngineError::new(
                    "unsupported_auth",
                    "This adapter does not accept a key.",
                ));
            }
            let key = key_env
                .map(|name| {
                    std::env::var(name).map_err(|_| {
                        EngineError::new("missing_key", "The selected key is unavailable.")
                    })
                })
                .transpose()?;
            let (receipt, data) = discovery::search_and_publish(
                &store,
                &project,
                &source,
                &query,
                limit,
                Credentials {
                    contact: contact.as_deref(),
                    openalex_key: key.as_deref(),
                    semantic_key: key.as_deref(),
                },
            )
            .await?;
            super::write_json(&serde_json::json!({"receipt":receipt,"count":data.papers.len()}))
        }
        ResearchCommand::AnalyzeEmg {
            db,
            project,
            provenance,
        } => {
            use athena_research::emg;
            use std::io::Read;
            let store = DesktopStore::open_existing(&db)?;
            store.require_project(&project)?;
            let mut bytes = Vec::new();
            std::io::stdin()
                .lock()
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| EngineError::new("invalid_emg", "Could not read the EMG CSV."))?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err(EngineError::new("invalid_emg", "CSV exceeds 4 MiB."));
            }
            let input = store.publish(&project, "emg-input.csv", "text/csv", None, &bytes)?;
            super::write_json(&emg::analyze(
                &store,
                &project,
                &emg::Pin::from(&input),
                provenance == "synthetic",
            )?)
        }
        ResearchCommand::PlanEmg { db, project, model } => {
            let hypothesis =
                serde_json::from_str(&super::read_prompt(None, 16 * 1024)?).map_err(|_| {
                    EngineError::new(
                        "invalid_emg",
                        "Supply a condition hypothesis, source pin and assigned bots as JSON.",
                    )
                })?;
            super::write_json(&athena_research::emg::make_plan(
                &DesktopStore::open_existing(&db)?,
                &project,
                &model,
                hypothesis,
            )?)
        }
        ResearchCommand::Plan { db, project } => {
            let input: PlanInput = serde_json::from_str(&super::read_prompt(None, 16 * 1024)?)
                .map_err(|_| {
                    EngineError::new(
                        "invalid_plan",
                        "Supply a JSON numeric experiment plan on stdin.",
                    )
                })?;
            super::write_json(&trial::plan(
                &DesktopStore::open(&db, None)?,
                &project,
                input,
            )?)
        }
        ResearchCommand::Reproduce {
            db,
            project,
            plan_version,
        } => {
            let store = DesktopStore::open(&db, None)?;
            let cancel = athena_runtime::CancellationToken::new();
            let signal = cancel.clone();
            let signal_task = tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    signal.cancel()
                }
            });
            let outcome = trial::reproduce(
                &store,
                &project,
                plan_version,
                endpoint.unwrap_or("http://127.0.0.1:11434"),
                cancel,
            )
            .await;
            signal_task.abort();
            super::write_json(&outcome?)
        }
        ResearchCommand::Manuscript {
            db,
            project,
            plan_version,
            source_edition,
            output_parent,
            compile,
        } => {
            let store = DesktopStore::open(&db, None)?;
            let sources = source_edition
                .iter()
                .map(|v| reference(v))
                .collect::<Result<Vec<_>, _>>()?;
            let out = athena_research::manuscript::render(
                &store,
                &project,
                plan_version,
                &sources,
                &output_parent,
                compile,
            )?;
            super::write_json(&out)
        }
        ResearchCommand::Bibliography {
            db,
            project,
            edition,
        } => {
            if edition.len() > 32 {
                return Err(EngineError::new(
                    "edition_limit",
                    "Select up to 32 editions.",
                ));
            }
            let store = DesktopStore::open(&db, None)?;
            let mut batches = Vec::new();
            for spec in edition {
                let (n, v) = reference(&spec)?;
                let (_, bytes) = store.publication(&project, n, v)?;
                let batch: Search = serde_json::from_slice(&bytes).map_err(|_| {
                    EngineError::new("invalid_metadata", "Expected a literature search edition.")
                })?;
                batches.push(batch);
            }
            let bib = discovery::bibliography(&batches);
            super::write_json(&store.publish(
                &project,
                "references.bib",
                "application/x-bibtex",
                None,
                bib.as_bytes(),
            )?)
        }
        ResearchCommand::Export {
            db,
            project,
            edition,
            output,
        } => {
            let (n, v) = reference(&edition)?;
            let store = DesktopStore::open(&db, None)?;
            let (receipt, bytes) = store.publication(&project, n, v)?;
            let err = || {
                EngineError::new(
                    "export_failed",
                    "Use a new filename in an existing writable directory.",
                )
            };
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|_| err())?;
            tmp.write_all(&bytes)
                .and_then(|_| tmp.as_file().sync_all())
                .map_err(|_| err())?;
            tmp.persist_noclobber(&output).map_err(|_| err())?;
            super::write_json(&receipt)
        }
    }
}
