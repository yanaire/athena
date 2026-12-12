use super::*;
use athena_research::autonomous::study::literature::review_prompt;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

const TERM: &str = "solar cell degradation";

#[test]
fn validates_the_same_bounded_public_phrases_as_the_study_engine() {
    assert!(validate(&[TERM.into(), "태양 전지 효율".into()]).is_ok());
    for terms in [
        vec![],
        vec!["https://example.org/ private".into()],
        vec!["solar cells".into(), "Solar Cells".into()],
        vec!["user@example.org personal records".into()],
    ] {
        assert!(validate(&terms).is_err());
    }
}

pub(crate) fn store() -> (tempfile::TempDir, DesktopStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&dir.path().join("private/research.db"), None).unwrap();
    store.create_project("fixture", "Literature test").unwrap();
    (dir, store)
}

// Exercise the real transport, parsing, and immutable local store. The client is
// pinned to an ephemeral numeric loopback socket, including article XML requests.
pub(crate) async fn fixture(
    store: &DesktopStore,
    project: &str,
    replies: Vec<(&'static str, String)>,
) -> Report {
    fixture_query(store, project, TERM, replies).await
}
pub(crate) async fn fixture_query(
    store: &DesktopStore,
    project: &str,
    term: &str,
    replies: Vec<(&'static str, String)>,
) -> Report {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = LiveClient::loopback(socket.local_addr().unwrap()).unwrap();
    let server = async {
        for (route, body) in replies {
            let (stream, _) = socket.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains(route), "Unexpected request {line}");
            if route.ends_with('?') {
                assert!(line.contains(&term.replace(' ', "+")));
            }
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            let mime = if body.starts_with('<') {
                "application/xml"
            } else {
                "application/json"
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            reader
                .into_inner()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    };
    let cancel = CancellationToken::new();
    let client = lookup(&client, store, project, vec![term.into()], &cancel);
    tokio::time::timeout(Duration::from_secs(8), async {
        let ((), report) = tokio::join!(server, client);
        report.unwrap()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn resolves_duplicates_tracks_pages_and_separates_full_text_from_abstracts() {
    let (_dir, store) = store();
    let pmc = json!({"resultList":{"result":[
        {"source":"MED","id":"1234567","pmcid":"PMC1234567","isOpenAccess":"Y",
         "doi":"10.5555/ABC","title":"Test cell","pubYear":"2024","abstractText":"Abstract only."},
        {"source":"MED","id":"1234568","title":"Second study",
         "abstractText":"<p>Only the abstract was available.</p>"},
        {"source":"MED","id":"1234569","title":"![cover](https://invalid.example)"}
    ]}});
    let crossref = json!({"message":{"total-results":1,"items":[{
        "DOI":"10.5555/abc","title":["Test cell"],"issued":{"date-parts":[[2025]]},
        "author":[{"given":"Ada","family":"Park"}]
    }]}});
    let xml = "<article><front><article-meta><article-id pub-id-type='pmcid'>PMC1234567</article-id></article-meta></front><body><p>Independent validation.</p></body></article>";
    let report = fixture(
        &store,
        "fixture",
        vec![
            ("/rest/search?", pmc.to_string()),
            ("/works?", crossref.to_string()),
            ("/rest/PMC1234567/fullTextXML ", xml.into()),
        ],
    )
    .await;
    let books = reading_editions(&store, "fixture", &report.discovery).unwrap();
    assert_eq!(books.len(), 1);
    assert!(books[0].0.starts_with("article-e-"));
    assert!(books[0].1.contains("Independent validation."));
    assert!(books[0].1.contains("https://doi.org/10.5555/abc"));
    let evidence = &report.evidence;
    assert_eq!(evidence["total"], 3);
    assert_eq!(evidence["truncated"], false);
    let full = &evidence["records"][0];
    assert_eq!(full["sources"], json!(["crossref", "europe-pmc"]));
    assert_eq!(full["doi"], "10.5555/abc");
    assert_eq!(full["authors"], json!(["Park, Ada"]));
    assert_eq!(full["year"], 2025);
    assert_eq!(full["metadata_differences"], json!(["year"]));
    assert_eq!(full["coverage"], "open_full_text");
    assert_eq!(full["excerpt"], "Independent validation.");
    assert_eq!(
        full["full_text_sha256"],
        format!("{:x}", Sha256::digest(xml))
    );
    assert_eq!(evidence["records"][1]["coverage"], "abstract");
    assert_eq!(
        evidence["records"][1]["excerpt"],
        "Only the abstract was available."
    );
    assert_eq!(evidence["records"][2]["coverage"], "metadata_only");
    assert!(evidence["records"][2]["excerpt"].is_null());
    assert!(report.markdown.contains("<https://doi.org/10.5555/abc>"));
    assert!(report
        .markdown
        .contains("<https://pubmed.ncbi.nlm.nih.gov/1234568/>"));
    assert!(!report.markdown.contains("![cover]"));
    assert!(!report.markdown.contains("127.0.0.1"));
    let prompt = review_prompt(TERM, &report.discovery).unwrap();
    assert!(prompt.contains(full["id"].as_str().unwrap()));
    for (i, attempt) in report.discovery.searches.iter().enumerate() {
        let pin = attempt.page.as_ref().unwrap();
        let (receipt, bytes) = store
            .publication("fixture", &pin.name, pin.version)
            .unwrap();
        assert_eq!(receipt, *pin);
        assert_eq!(
            evidence["searches"][i]["page_sha256"],
            format!("{:x}", Sha256::digest(bytes))
        );
    }
}

#[tokio::test]
async fn distinguishes_a_failed_provider_from_a_successful_empty_search() {
    let (_dir, store) = store();
    let report = fixture(
        &store,
        "fixture",
        vec![
            ("/rest/search?", "{}".into()),
            (
                "/works?",
                json!({"message":{"total-results":0,"items":[]}}).to_string(),
            ),
        ],
    )
    .await;
    assert_eq!(report.evidence["total"], 0);
    assert_eq!(
        report.evidence["searches"][0]["error_code"],
        "invalid_metadata"
    );
    assert!(report.evidence["searches"][0]["count"].is_null());
    assert_eq!(report.evidence["searches"][1]["count"], 0);
    assert!(report.markdown.contains("검색 실패"));
}

#[tokio::test]
async fn cancelled_turn_stops_before_any_request() {
    let (_dir, store) = store();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = LiveClient::loopback(listener.local_addr().unwrap()).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = lookup(&client, &store, "fixture", vec![TERM.into()], &cancel)
        .await
        .unwrap_err();
    assert_eq!(error.code, "cancelled");
}

#[tokio::test]
async fn successive_searches_preserve_citable_editions_and_prefer_richer_passages() {
    let (_directory, store) = store();
    let crossref = json!({"message":{"total-results":0,"items":[]}});
    let pmc = |rows: Value| json!({"resultList":{"result":rows}});
    let sources = |p: Value| {
        vec![
            ("/rest/search?", p.to_string()),
            ("/works?", crossref.to_string()),
        ]
    };
    let first=fixture(&store,"fixture",sources(pmc(json!([
        {"source":"MED","id":"1234556","title":"Cells","doi":"10.5555/abc"},
        {"source":"MED","id":"1234557","title":"Contact degradation","abstractText":"We studied contacts under heat."}
    ])))).await;
    let old = first.discovery.records[0].id.clone();
    let other = first.discovery.records[1].id.clone();
    // The fixture uses a separate cache to represent a second public query.
    let (_next_dir, next_store) = super::tests::store();
    let next=fixture(&next_store,"fixture",sources(pmc(json!([
        {"source":"MED","id":"1234556","title":"Cells","doi":"10.5555/abc","abstractText":"We measured degradation over time."},
        {"source":"MED","id":"1234558","title":"Moisture","abstractText":"Humidity was controlled throughout."}
    ])))).await;
    let merged = combine(first.discovery, next.discovery, &["solar contact".into()]).unwrap();
    assert_eq!(merged.discovery.records.len(), 3);
    assert_eq!(merged.discovery.searches.len(), 4);
    assert!(merged
        .discovery
        .records
        .iter()
        .find(|r| r.id == old)
        .unwrap()
        .excerpt
        .is_some());
    let prompt = review_prompt("study", &merged.discovery).unwrap();
    for expected in [old.as_str(), other.as_str(), "Moisture"] {
        assert!(prompt.contains(expected), "{prompt}");
    }
}
