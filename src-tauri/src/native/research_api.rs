//! Research actions exposed to the operator in the project's native desktop.
use super::{host, Result};
use athena_core::EngineError;
use athena_research::{
    discovery::{self, Credentials},
    trial,
};
use serde_json::{json, Value};
use tauri::AppHandle;

#[tauri::command]
pub(crate) async fn native_paper_search(
    app: AppHandle,
    project_id: String,
    source: String,
    query: String,
) -> Result<Value> {
    if !matches!(source.as_str(), "crossref" | "pubmed" | "europe-pmc") {
        return Err(EngineError::new(
            "unknown_source",
            "Select a supported desktop literature index.",
        ));
    }
    let host = host(&app)?;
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
    let board = trial::board(&host.store, &project_id, version)?;
    if board["plan"]["sha256"].as_str() != Some(sha256.as_str()) {
        return Err(EngineError::new(
            "integrity_error",
            "The experiment plan differs from the selected edition.",
        ));
    }
    Ok(board)
}
