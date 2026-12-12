//! Save one explicitly approved open-access PDF from a pinned evidence record.
//! URLs, paths, source versions and row numbers are never model inputs.
use crate::literature::{line, markdown};
use athena_core::EngineError;
use athena_research::{
    autonomous::study::{cancelled, literature::Discovery},
    intelligence::{live, Library},
    literature_pdf::{self, Candidate},
};
use athena_runtime::CancellationToken;
use athena_storage::{
    publication::{Receipt, MAX_PUBLICATION_BYTES},
    DesktopStore,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, EngineError>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Selection {
    evidence_id: String,
}

struct Pinned {
    candidate: Candidate,
    title: String,
    edition: Receipt,
}

fn unavailable() -> EngineError {
    EngineError::new(
        "pdf_not_eligible",
        "Choose an evidenceId with an eligible public PDF from the current study.",
    )
}

fn resolve(store: &DesktopStore, project: &str, discovery: &Discovery, id: &str) -> Result<Pinned> {
    let mut records = discovery.records.iter().filter(|record| record.id == id);
    let record = records.next().ok_or_else(unavailable)?;
    if records.next().is_some()
        || !record
            .origins
            .iter()
            .any(|o| matches!(o.provider.as_str(), "europe-pmc" | "arxiv"))
    {
        return Err(unavailable());
    }
    // Reconstruct the same unified identity as the study, including any
    // Crossref aliases. A valid edition from a different paper is insufficient.
    let pins: Vec<_> = record
        .origins
        .iter()
        .map(|origin| origin.edition.clone())
        .collect();
    let library = Library::load(store, project, &pins)?;
    let mut papers = library.papers().values();
    let paper = papers.next().ok_or_else(unavailable)?;
    let canonical = format!("e-{:x}", Sha256::digest(paper.id.as_bytes()));
    if papers.next().is_some() || id != &canonical[..26] || paper.origins.len() != pins.len() {
        return Err(unavailable());
    }
    for origin in &paper.origins {
        let source = library.source(origin).ok_or_else(unavailable)?;
        let provider = origin.provider.adapter().name;
        let Some(candidate) = literature_pdf::candidate(provider, &source.metadata) else {
            continue;
        };
        let pin = record
            .origins
            .iter()
            .find(|o| o.provider == provider && o.edition == source.edition)
            .ok_or_else(unavailable)?;
        // live::add_to_project stores a one-paper edition at index zero.
        // Its original page can have a different index. Verify both pins.
        if origin.index != 0
            || !discovery.receipts.contains(&pin.edition)
            || !discovery.receipts.contains(&pin.page.page)
            || !discovery
                .searches
                .iter()
                .any(|s| s.provider == provider && s.page.as_ref() == Some(&pin.page.page))
            || live::paper_details(store, project, &pin.page)?.raw != source.metadata.raw
        {
            return Err(unavailable());
        }
        return Ok(Pinned {
            candidate,
            title: line(&source.metadata.title, 384),
            edition: source.edition.clone(),
        });
    }
    Err(unavailable())
}

pub(crate) fn available(store: &DesktopStore, project: &str, discovery: &Discovery) -> Value {
    Value::Array(
        discovery
            .records
            .iter()
            .filter_map(|record| {
                let pin = resolve(store, project, discovery, &record.id).ok()?;
                Some(json!({"evidenceId":record.id,"title":pin.title}))
            })
            .collect(),
    )
}

fn selected(
    store: &DesktopStore,
    project: &str,
    discovery: &Discovery,
    input: &Value,
) -> Result<Pinned> {
    if !input.is_object() {
        return Err(unavailable());
    }
    let request: Selection = serde_json::from_value(input.clone()).map_err(|_| unavailable())?;
    resolve(store, project, discovery, &request.evidence_id)
}

pub(crate) fn preview(
    store: &DesktopStore,
    project: &str,
    discovery: &Discovery,
    input: &Value,
) -> Result<String> {
    let pin = selected(store, project, discovery, input)?;
    Ok(format!(
        "이 공개 논문 PDF를 내려받아 프로젝트 서재에 저장할까요?\n{}\n{}\n최대 {} MiB · 출처 v{} · SHA-256 {}",
        markdown(&pin.title),pin.candidate.address(),MAX_PUBLICATION_BYTES/(1024*1024),pin.edition.version,pin.edition.sha256))
}

pub(crate) async fn save(
    store: &DesktopStore,
    project: &str,
    discovery: &Discovery,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<Receipt> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let pin = selected(store, project, discovery, input)?;
    // The native client pins allowed HTTPS origins, bounds the response, and
    // checks the MIME type, signature and EOF before the atomic publication.
    let download = cancel
        .run_until_cancelled(pin.candidate.fetch())
        .await
        .ok_or_else(cancelled)??;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let saved =
        literature_pdf::publish(store, project, &pin.edition, 0, &pin.candidate, &download)?;
    // Retain the matching source JSON privately, outside the Results ledger.
    saved
        .files
        .into_iter()
        .find(|r| {
            r.project == project && r.media_type == "application/pdf" && r.name.ends_with(".pdf")
        })
        .ok_or_else(unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::literature::{fixture, store};

    const PROJECT: &str = "fixture";
    const URL: &str = "https://europepmc.org/articles/PMC1234567?pdf=render";

    async fn discovered(store: &DesktopStore, url: &str) -> Discovery {
        let page = json!({"resultList":{"result":[
            {"source":"MED","id":"1234566","title":"Metadata only"},
            {"source":"MED","id":"1234567","doi":"10.5555/abc","title":"Public cell study","pmcid":"PMC1234567",
             "isOpenAccess":"Y","fullTextUrlList":{"fullTextUrl":[
                {"documentStyle":"pdf","availabilityCode":"OA","url":url}
             ]}}
        ]}});
        let crossref = json!({"message":{"total-results":1,"items":[{
            "DOI":"10.5555/abc","title":["Public cell study"]
        }]}});
        let xml="<article><front><article-meta><article-id pub-id-type='pmcid'>PMC1234567</article-id></article-meta></front><body><p>Test article text.</p></body></article>";
        fixture(
            store,
            PROJECT,
            vec![
                ("/rest/search?", page.to_string()),
                ("/works?", crossref.to_string()),
                ("/rest/PMC1234567/fullTextXML ", xml.into()),
            ],
        )
        .await
        .discovery
    }

    #[tokio::test]
    async fn reopens_the_exact_single_paper_edition_instead_of_the_latest_search() {
        let (_dir, db) = store();
        let discovery = discovered(&db, URL).await;
        let paper = discovery.records.iter().find(|r| r.doi.is_some()).unwrap();
        let origin = paper
            .origins
            .iter()
            .find(|o| o.provider == "europe-pmc")
            .unwrap();
        assert_eq!(origin.page.index, 1);
        assert_eq!(paper.origins.len(), 2);
        let newer = db
            .publish(
                PROJECT,
                &origin.edition.name,
                "application/json",
                None,
                b"{}",
            )
            .unwrap();
        assert!(newer.version > origin.edition.version);
        assert_eq!(
            available(&db, PROJECT, &discovery),
            json!([{"evidenceId":paper.id,"title":"Public cell study"}])
        );
        let input = json!({"evidenceId":paper.id});
        let prompt = preview(&db, PROJECT, &discovery, &input).unwrap();
        for text in [URL, &origin.edition.sha256, "Public cell study", "8 MiB"] {
            assert!(prompt.contains(text), "{prompt}");
        }
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            save(&db, PROJECT, &discovery, &input, &cancel)
                .await
                .unwrap_err()
                .code,
            "cancelled"
        );
        for invalid in [
            json!([paper.id]),
            json!({"evidenceId":paper.id,"url":URL}),
            json!({"url":URL}),
            json!({"evidenceId":"e-unknown"}),
            json!({"evidenceId":discovery.records.iter().find(|r|r.doi.is_none()).unwrap().id}),
        ] {
            assert!(preview(&db, PROJECT, &discovery, &invalid).is_err());
        }
    }

    #[tokio::test]
    async fn rejects_unapproved_pdf_locations_and_altered_source_pins() {
        let (_dir, db) = store();
        let hostile = discovered(&db, "https://example.org/document.pdf").await;
        assert_eq!(available(&db, PROJECT, &hostile), json!([]));

        let (_dir, db) = store();
        let mut discovery = discovered(&db, URL).await;
        let paper = discovery
            .records
            .iter_mut()
            .find(|r| r.doi.is_some())
            .unwrap();
        let input = json!({"evidenceId":paper.id});
        let origin = paper
            .origins
            .iter_mut()
            .find(|o| o.provider == "europe-pmc")
            .unwrap();
        origin.page.index = 0;
        assert!(preview(&db, PROJECT, &discovery, &input).is_err());
        let paper = discovery
            .records
            .iter_mut()
            .find(|r| r.doi.is_some())
            .unwrap();
        let origin = paper
            .origins
            .iter_mut()
            .find(|o| o.provider == "europe-pmc")
            .unwrap();
        origin.page.index = 1;
        origin.edition.sha256 = "0".repeat(64);
        assert_eq!(available(&db, PROJECT, &discovery), json!([]));
        assert!(preview(&db, PROJECT, &discovery, &input).is_err());
    }
}
