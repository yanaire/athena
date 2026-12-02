//! Research actions exposed to the operator in the project's native desktop.
pub(crate) mod workflow;
use super::{browser::selected_project, host, publications::verified_edition, Result};
use athena_core::EngineError;
use athena_research::{
    citations,
    discovery::{self, Credentials},
    intelligence::live::{self, LiveClient, PageQuery, PaperRef, PdfPage},
    trial,
};
use athena_storage::{publication::Receipt, DesktopStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

/// Additional literature operations share the registered desktop command. Legacy
/// callers can continue passing only projectId, source and query.
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum LiteratureAction {
    Search {
        input: PageQuery,
        request_id: String,
    },
    Cancel {
        request_id: String,
    },
    PaperDetails {
        paper: PaperRef,
    },
    OaStatus {
        paper: PaperRef,
    },
    CitationGraph {
        editions: Vec<Receipt>,
    },
    SavePdfPage {
        page: PdfPage,
    },
    EvidenceViewer {
        transcript: Receipt,
    },
    SourcePassage {
        transcript: Receipt,
        start_byte: usize,
        end_byte: usize,
    },
    ExportCitation {
        paper: PaperRef,
    },
    AddToProject {
        paper: PaperRef,
    },
}

type RequestKey = (String, String);
static SEARCHES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<RequestKey, athena_runtime::CancellationToken>>,
> = std::sync::LazyLock::new(Default::default);

struct ActiveSearch(RequestKey);
impl Drop for ActiveSearch {
    fn drop(&mut self) {
        if let Ok(mut active) = SEARCHES.lock() {
            active.remove(&self.0);
        }
    }
}

async fn literature_action(
    store: &DesktopStore,
    project: &str,
    action: LiteratureAction,
) -> Result<Value> {
    use LiteratureAction::*;
    selected_project(store, project)?;
    let busy = || {
        EngineError::new(
            "request_unavailable",
            "Literature request registry is unavailable.",
        )
    };
    let value = match action {
        Search { input, request_id } => {
            if uuid::Uuid::parse_str(&request_id).is_err() {
                return Err(EngineError::new(
                    "invalid_request",
                    "Supply a unique search request ID.",
                ));
            }
            let client = LiveClient::new(&athena_core::network::NetworkPolicy::from_env()?)?;
            let token = athena_runtime::CancellationToken::new();
            let key = (project.to_owned(), request_id);
            {
                let mut active = SEARCHES.lock().map_err(|_| busy())?;
                if active.contains_key(&key) {
                    return Err(EngineError::new(
                        "duplicate_request",
                        "This search request is already active.",
                    ));
                }
                active.insert(key.clone(), token.clone());
            }
            let _guard = ActiveSearch(key);
            let result = client
                .search(
                    store,
                    project,
                    &input,
                    &live::Credentials::from_env(),
                    &token,
                )
                .await?;
            selected_project(store, project)?;
            json!(result)
        }
        Cancel { request_id } => {
            let active = SEARCHES.lock().map_err(|_| busy())?;
            let token = active.get(&(project.to_owned(), request_id));
            if let Some(token) = token {
                token.cancel();
            }
            json!({"cancelled": token.is_some()})
        }
        PaperDetails { paper } => json!(live::paper_details(store, project, &paper)?),
        OaStatus { paper } => live::oa_status(store, project, &paper)?,
        CitationGraph { editions } => live::citation_graph(store, project, &editions)?,
        SavePdfPage { page } => json!(live::save_pdf_page(store, project, &page)?),
        EvidenceViewer { transcript } => json!(live::evidence_viewer(store, project, &transcript)?),
        SourcePassage {
            transcript,
            start_byte,
            end_byte,
        } => json!(live::source_passage(
            store,
            project,
            &transcript,
            start_byte,
            end_byte
        )?),
        ExportCitation { paper } => json!(live::export_citation(store, project, &paper)?),
        AddToProject { paper } => json!(live::add_to_project(store, project, &paper)?),
    };
    Ok(value)
}

#[tauri::command]
pub(crate) async fn native_paper_search(
    app: AppHandle,
    project_id: String,
    source: Option<String>,
    query: Option<String>,
    literature: Option<LiteratureAction>,
) -> Result<Value> {
    if let Some(action) = literature {
        return literature_action(&host(&app)?.store, &project_id, action).await;
    }
    let source = source.unwrap_or_default();
    let query = query.unwrap_or_default();
    if !matches!(
        source.as_str(),
        "crossref" | "pubmed" | "europe-pmc" | "arxiv"
    ) {
        return Err(EngineError::new(
            "unknown_source",
            "Select a supported desktop literature index.",
        ));
    }
    let host = host(&app)?;
    selected_project(&host.store, &project_id)?;
    let (receipt, records) = discovery::search_and_publish(
        &host.store,
        &project_id,
        &source,
        &query,
        5,
        Credentials {
            contact: None,
            openalex_key: None,
            semantic_key: None,
        },
    )
    .await?;
    let papers: Vec<_> = records
        .papers
        .into_iter()
        .map(|p| json!({"title":p.title,"year":p.year,"id":p.id,"doi":p.doi}))
        .collect();
    Ok(json!({"receipt":receipt,"papers":papers}))
}

#[tauri::command]
pub(crate) async fn native_research_board(
    app: AppHandle,
    project_id: String,
    version: u64,
    sha256: String,
) -> Result<Value> {
    let host = host(&app)?;
    selected_project(&host.store, &project_id)?;
    let board = trial::board(&host.store, &project_id, version)?;
    if board["plan"]["sha256"].as_str() != Some(sha256.as_str()) {
        return Err(EngineError::new(
            "integrity_error",
            "The experiment plan differs from the selected edition.",
        ));
    }
    Ok(board)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum CitationStatus {
    MetadataMatch,
    PartialMetadataMatch,
    MetadataDifference,
    NotFoundAtCrossref,
}

#[derive(Deserialize)]
struct CitationReport {
    schema_version: u8,
    source: Receipt,
    doi: String,
    authority: String,
    comparison: CitationComparison,
}

#[derive(Deserialize)]
struct CitationComparison {
    status: CitationStatus,
    claim_support_assessed: bool,
}

#[derive(Serialize)]
pub(crate) struct CitationVerification {
    receipt: Receipt,
    status: CitationStatus,
}

fn invalid_report() -> EngineError {
    EngineError::new(
        "invalid_citation_report",
        "The saved citation report could not be verified.",
    )
}

async fn verify_citation(
    store: &DesktopStore,
    project: &str,
    name: &str,
    version: u64,
    sha256: &str,
    doi: &str,
) -> Result<CitationVerification> {
    selected_project(store, project)?;
    let (source, _) = verified_edition(store, project, name, version, sha256)?;
    let receipt = citations::verify(store, project, name, version, doi).await?;
    if receipt.name != "citation-verification.json"
        || receipt.project != project
        || receipt.media_type != "application/json"
    {
        return Err(invalid_report());
    }
    let (_, bytes) = verified_edition(
        store,
        project,
        &receipt.name,
        receipt.version,
        &receipt.sha256,
    )?;
    let report: CitationReport = serde_json::from_slice(&bytes).map_err(|_| invalid_report())?;
    if report.schema_version != 1
        || report.source != source
        || Some(report.doi) != discovery::doi(doi)
        || report.authority != "Crossref"
        || report.comparison.claim_support_assessed
    {
        return Err(invalid_report());
    }
    Ok(CitationVerification {
        receipt,
        status: report.comparison.status,
    })
}

#[tauri::command]
pub(crate) async fn native_verify_citation(
    app: AppHandle,
    project_id: String,
    name: String,
    version: u64,
    sha256: String,
    doi: String,
) -> Result<CitationVerification> {
    verify_citation(
        &host(&app)?.store,
        &project_id,
        &name,
        version,
        &sha256,
        &doi,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citation_verification_rejects_wrong_project_digest_or_doi_before_crossref() {
        tauri::async_runtime::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let store = crate::native::open_test_store(directory.path());
            store.create_project("study", "Study").unwrap();
            store.create_project("other", "Other study").unwrap();
            let name = "discovery-crossref.json";
            let data = json!({"provider":"crossref","query":"local sample","retrieved_unix":0,"papers":[{
              "id":"10.1234/saved","doi":"10.1234/saved","title":"Saved title","year":2024,"authors":[],"oa_url":null,"raw":{}
            }]});
            let receipt = store
                .publish(
                    "study",
                    name,
                    "application/json",
                    None,
                    &serde_json::to_vec(&data).unwrap(),
                )
                .unwrap();
            for (digest, doi, code) in [
                (
                    receipt.sha256.clone(),
                    "10.1234/saved",
                    "browser_project_changed",
                ),
                (
                    "0".repeat(64),
                    "10.1234/saved",
                    "publication_digest_changed",
                ),
                (receipt.sha256.clone(), "10.1234/absent", "invalid_citation"),
            ] {
                let failure = verify_citation(&store, "study", name, receipt.version, &digest, doi)
                    .await
                    .err()
                    .unwrap();
                assert_eq!(failure.code, code);
                store.select_project("study").unwrap();
            }
            assert_eq!(
                store.publications_page("study", None).unwrap().editions,
                vec![receipt]
            );
        });
    }
}
