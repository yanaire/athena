//! Research actions exposed to the operator in the project's native desktop.
pub(crate) mod workflow;
use super::{browser::selected_project, host, publications::verified_edition, NativeHost, Result};
use athena_core::EngineError;
use athena_research::{
    citations,
    discovery::{self, Credentials},
    fts_index::{EvidenceClaim, EvidenceIndex, EvidencePaper},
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
    IndexEvidence {
        papers: Vec<EvidencePaperInput>,
    },
    SearchEvidence {
        query: String,
        limit: Option<u32>,
    },
    ExportCitation {
        paper: PaperRef,
    },
    AddToProject {
        paper: PaperRef,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EvidencePaperInput {
    citation: String,
    title: String,
    #[serde(default)]
    abstract_text: String,
    claims: Vec<EvidenceClaimInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceClaimInput {
    key: String,
    text: String,
    locator: String,
    source_sha256: String,
}

fn decode_source_sha256(hex: &str) -> Result<[u8; 32]> {
    let invalid = || {
        EngineError::new(
            "invalid_evidence_index",
            "Expected a 64-character lowercase SHA-256 digest.",
        )
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
    }
    Ok(digest)
}

impl EvidencePaperInput {
    fn into_paper(self) -> Result<EvidencePaper> {
        let claims = self
            .claims
            .into_iter()
            .map(|claim| {
                Ok(EvidenceClaim {
                    key: claim.key,
                    text: claim.text,
                    locator: claim.locator,
                    source_sha256: decode_source_sha256(&claim.source_sha256)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(EvidencePaper {
            citation: self.citation,
            title: self.title,
            abstract_text: self.abstract_text,
            claims,
        })
    }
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
    native: &NativeHost,
    project: &str,
    action: LiteratureAction,
) -> Result<Value> {
    use LiteratureAction::*;
    let store = &native.store;
    selected_project(store, project)?;
    let evidence_index = || {
        let evidence_dir = native.migration_backups.with_file_name("evidence-index");
        EvidenceIndex::open_with_helper(
            &evidence_dir,
            project,
            native.windows_storage_helper.as_deref(),
        )
    };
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
        IndexEvidence { papers } => {
            if papers.len() > 64 {
                return Err(EngineError::new(
                    "invalid_evidence_index",
                    "Index at most 64 papers per request.",
                ));
            }
            let papers = papers
                .into_iter()
                .map(EvidencePaperInput::into_paper)
                .collect::<Result<Vec<_>>>()?;
            let indexed_claims: usize = papers.iter().map(|paper| paper.claims.len()).sum();
            evidence_index()?.upsert(&papers)?;
            json!({ "indexed_papers": papers.len(), "indexed_claims": indexed_claims })
        }
        SearchEvidence { query, limit } => {
            let limit = limit.unwrap_or(20);
            if !(1..=100).contains(&limit) {
                return Err(EngineError::new(
                    "invalid_evidence_index",
                    "Use a search limit from 1 to 100.",
                ));
            }
            let hits: Vec<_> = evidence_index()?.search(&query, limit)?.into_iter().map(|hit| {
                let digest = sha2::digest::Output::<sha2::Sha256>::from(hit.claim.source_sha256);
                json!({
                    "citation": hit.citation, "title": hit.title, "rank": hit.rank,
                    "claim": { "key": hit.claim.key, "text": hit.claim.text, "locator": hit.claim.locator, "source_sha256": format!("{digest:x}") }
                })
            }).collect();
            selected_project(store, project)?;
            json!({ "hits": hits })
        }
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
        return literature_action(host(&app)?.as_ref(), &project_id, action).await;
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

    fn evidence_host() -> (tempfile::TempDir, std::sync::Arc<NativeHost>) {
        let directory = tempfile::tempdir().unwrap();
        let native = NativeHost::open(
            &directory.path().join("private/workspace.sqlite"),
            crate::native::test_storage_helper(),
            "http://127.0.0.1:11434",
        )
        .unwrap();
        native.store.create_project("study", "Study").unwrap();
        (directory, native)
    }

    async fn action(native: &NativeHost, project: &str, wire: Value) -> Result<Value> {
        literature_action(native, project, serde_json::from_value(wire).unwrap()).await
    }

    fn evidence_paper(citation: &str, text: &str) -> Value {
        json!({
            "citation": citation, "title": "Field study", "claims": [{
                "key": "span-1", "text": text, "locator": "study.pdf v2 p.3 [8,24)",
                "source_sha256": "0123456789abcdef".repeat(4)
            }]
        })
    }

    #[test]
    fn local_evidence_search_orders_claims_by_bm25_with_exact_provenance() {
        tauri::async_runtime::block_on(async {
            let (_directory, native) = evidence_host();
            let search = json!({"operation": "search_evidence", "query": "radar"});
            assert_eq!(
                action(&native, "study", search.clone()).await.unwrap(),
                json!({"hits": []})
            );
            let background = evidence_paper(
                "10.1234/background",
                "Single radar observation among several other measurements",
            );
            let focused = evidence_paper("10.1234/focused", "radar radar radar");
            let index = json!({"operation": "index_evidence", "papers": [background, focused]});
            assert_eq!(
                action(&native, "study", index).await.unwrap(),
                json!({"indexed_papers": 2, "indexed_claims": 2})
            );
            let result = action(&native, "study", search.clone()).await.unwrap();
            let hits = result["hits"].as_array().unwrap();
            assert_eq!(hits.len(), 2);
            assert!(hits[0]["rank"].as_f64().unwrap() < hits[1]["rank"].as_f64().unwrap());
            for (hit, paper) in hits.iter().zip([focused, background]) {
                assert_eq!(hit["citation"], paper["citation"]);
                assert_eq!(hit["title"], paper["title"]);
                assert_eq!(hit["claim"], paper["claims"][0]);
            }
            let mut limited = search;
            limited["limit"] = json!(1);
            assert_eq!(
                action(&native, "study", limited).await.unwrap()["hits"],
                json!([hits[0]])
            );
        });
    }

    #[test]
    fn local_evidence_rejects_invalid_digests_batches_and_queries() {
        tauri::async_runtime::block_on(async {
            let (_directory, native) = evidence_host();
            let paper = evidence_paper("10.1234/sample", "radar");
            for digest in [
                "0".repeat(63),
                "a".repeat(65),
                "AB".repeat(32),
                "0g".repeat(32),
                "é".repeat(32),
            ] {
                let mut bad = paper.clone();
                bad["claims"][0]["source_sha256"] = json!(digest);
                let index = json!({"operation": "index_evidence", "papers": [paper, bad]});
                assert_eq!(
                    action(&native, "study", index).await.unwrap_err().code,
                    "invalid_evidence_index"
                );
            }
            let oversized = json!({"operation": "index_evidence", "papers": vec![paper; 65]});
            assert_eq!(
                action(&native, "study", oversized).await.unwrap_err().code,
                "invalid_evidence_index"
            );
            for (query, limit) in [(" ", 20), ("radar", 0), ("radar", 101)] {
                let search =
                    json!({"operation": "search_evidence", "query": query, "limit": limit});
                assert_eq!(
                    action(&native, "study", search).await.unwrap_err().code,
                    "invalid_evidence_index"
                );
            }
            let search = json!({"operation": "search_evidence", "query": "radar", "limit": 100});
            assert_eq!(
                action(&native, "study", search).await.unwrap(),
                json!({"hits": []})
            );
        });
    }

    #[test]
    fn local_evidence_checks_selection_and_keeps_project_indexes_separate() {
        tauri::async_runtime::block_on(async {
            let (_directory, native) = evidence_host();
            let index = |text| json!({"operation": "index_evidence", "papers": [evidence_paper("shared-citation", text)]});
            let search = |query| json!({"operation": "search_evidence", "query": query});
            action(&native, "study", index("radar")).await.unwrap();
            native.store.create_project("other", "Other").unwrap();
            for request in [index("foreign"), search("radar")] {
                assert_eq!(
                    action(&native, "study", request).await.unwrap_err().code,
                    "browser_project_changed"
                );
            }
            action(&native, "other", index("optical")).await.unwrap();
            assert_eq!(
                action(&native, "other", search("radar")).await.unwrap(),
                json!({"hits": []})
            );
            assert_eq!(
                action(&native, "other", search("optical")).await.unwrap()["hits"][0]["claim"]
                    ["text"],
                "optical"
            );
            native.store.select_project("study").unwrap();
            assert_eq!(
                action(&native, "study", search("optical")).await.unwrap(),
                json!({"hits": []})
            );
            assert_eq!(
                action(&native, "study", search("radar")).await.unwrap()["hits"][0]["claim"]
                    ["text"],
                "radar"
            );
        });
    }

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
