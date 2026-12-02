//! TCP loopback exercises the real HTTP client with synthetic EMG records.
//! Only the explicitly ignored smoke test contacts external literature services.
use athena_core::network::NetworkPolicy;
use athena_research::intelligence::{
    live::{self, Credentials, LiveClient, Page, PageQuery, PaperRef, PdfPage, SearchStatus},
    ClaimStatus, Document, EvidenceGraph, Finding, Library, Provider, SpanSelection, TextSource,
};
use athena_runtime::CancellationToken;
use athena_storage::{publication::Receipt, DesktopStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

const TERM: &str = "surface EMG & hand gestures";
const TITLE: &str = "Classification of hand gestures from surface EMG";
const DOI: &str = "10.5555/emg";
const PROJECT: &str = "study";
const EMAIL: &str = "fixture@example.invalid";

fn credentials() -> Credentials {
    Credentials {
        contact_email: Some(EMAIL.into()),
        openalex_key: Some("key-openalex".into()),
        semantic_key: Some("key-semantic".into()),
        ncbi_key: Some("key-ncbi".into()),
    }
}
fn query(p: Provider, cursor: Option<String>) -> PageQuery {
    PageQuery {
        provider: p.adapter().name.into(),
        query: if p == Provider::Unpaywall { DOI } else { TERM }.into(),
        limit: 1,
        cursor,
    }
}
fn store() -> (tempfile::TempDir, DesktopStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = DesktopStore::open(&dir.path().join("private/project.db"), None).unwrap();
    store.create_project(PROJECT, "EMG study").unwrap();
    store.create_project("other", "Other").unwrap();
    (dir, store)
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct Reply {
    path: &'static str,
    params: Vec<(&'static str, String)>,
    body: String,
    status: u16,
    retry: Option<u32>,
    semantic_header: bool,
}
impl Reply {
    fn json(path: &'static str, params: &[(&'static str, &str)], body: Value) -> Self {
        Self {
            path,
            params: params.iter().map(|(k, v)| (*k, v.to_string())).collect(),
            body: body.to_string(),
            status: 200,
            retry: None,
            semantic_header: false,
        }
    }
}
fn script(p: Provider, second: bool) -> Vec<Reply> {
    use Provider::*;
    let offset = if second { "1" } else { "0" };
    let cursor = if second { "opaque +/=" } else { "*" };
    let next = (!second).then_some("opaque +/=");
    let doi = if second { "10.5555/peer" } else { DOI };
    let id = if second { "124" } else { "123" };
    let reply = match p {
        Crossref => Reply::json(
            "/works",
            &[
                ("query.bibliographic", TERM),
                ("rows", "1"),
                ("offset", offset),
                ("mailto", EMAIL),
            ],
            json!({"message":{"total-results":2,"items":[{"DOI":doi,"title":[TITLE],"issued":{"date-parts":[[2024]]},"author":[{"family":"Lee","given":"Ada"}],"reference":[{"DOI":"10.5555/shared"}]}]}}),
        ),
        OpenAlex => Reply::json(
            "/works",
            &[
                ("search", TERM),
                ("per_page", "1"),
                ("cursor", cursor),
                ("api_key", "key-openalex"),
            ],
            json!({"meta":{"next_cursor":next},"results":[{"id":format!("https://openalex.org/W{id}"),"display_name":TITLE,"doi":doi,"open_access":{"is_oa":true}}]}),
        ),
        Pubmed => {
            return vec![
                Reply::json(
                    "/entrez/eutils/esearch.fcgi",
                    &[
                        ("db", "pubmed"),
                        ("retmode", "json"),
                        ("tool", "athena"),
                        ("email", EMAIL),
                        ("api_key", "key-ncbi"),
                        ("term", TERM),
                        ("retstart", offset),
                        ("retmax", "1"),
                    ],
                    json!({"esearchresult":{"count":"2","idlist":[id]}}),
                ),
                Reply::json(
                    "/entrez/eutils/esummary.fcgi",
                    &[
                        ("db", "pubmed"),
                        ("retmode", "json"),
                        ("tool", "athena"),
                        ("email", EMAIL),
                        ("api_key", "key-ncbi"),
                        ("id", id),
                    ],
                    json!({"result":{(id):{"uid":id,"title":TITLE,"articleids":[{"idtype":"doi","value":doi}]}}}),
                ),
            ]
        }
        EuropePmc => Reply::json(
            "/europepmc/webservices/rest/search",
            &[
                ("query", TERM),
                ("format", "json"),
                ("resultType", "core"),
                ("pageSize", "1"),
                ("cursorMark", cursor),
            ],
            json!({"nextCursorMark":next,"resultList":{"result":[{"source":"MED","id":id,"doi":doi,"title":TITLE,"isOpenAccess":"Y"}]}}),
        ),
        SemanticScholar => {
            let mut r = Reply::json(
                "/graph/v1/paper/search",
                &[
                    ("query", TERM),
                    ("offset", offset),
                    ("limit", "1"),
                    (
                        "fields",
                        "title,year,authors,externalIds,isOpenAccess,openAccessPdf",
                    ),
                ],
                json!({"next":(!second).then_some(1),"data":[{"paperId":id,"title":TITLE,"externalIds":{"DOI":doi}}]}),
            );
            r.semantic_header = true;
            r
        }
        Unpaywall => Reply::json(
            "/v2/10.5555/emg",
            &[("email", EMAIL)],
            json!({"doi":DOI,"title":TITLE,"is_oa":true}),
        ),
        Arxiv => {
            let mut r = Reply::json(
                "/api/query",
                &[
                    ("search_query", &format!("all:{TERM}")),
                    ("start", offset),
                    ("max_results", "1"),
                ],
                Value::Null,
            );
            r.body = format!(
                r#"<feed xmlns="http://www.w3.org/2005/Atom" xmlns:os="http://a9.com/-/spec/opensearch/1.1/" xmlns:arxiv="http://arxiv.org/schemas/atom"><os:totalResults>2</os:totalResults><entry><id>http://arxiv.org/abs/2405.00{id}v2</id><published>2024-05-10</published><title>{TITLE}</title><arxiv:doi>{doi}</arxiv:doi></entry></feed>"#
            );
            r
        }
    };
    vec![reply]
}

fn serve(replies: Vec<Reply>) -> (LiveClient, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .expect("TCP loopback fixture requires local socket permission");
    let client = LiveClient::loopback(listener.local_addr().unwrap()).unwrap();
    let server = thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut lines = BufReader::new(&stream).lines();
            let request = lines.next().unwrap().unwrap();
            let target = request
                .strip_prefix("GET ")
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap();
            let url = reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
            assert_eq!(url.path(), reply.path);
            let params: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
            for (k, v) in &reply.params {
                assert_eq!(params.get(*k), Some(v), "{k}");
            }
            let headers: Vec<_> = lines
                .map_while(|line| {
                    let line = line.unwrap();
                    (!line.is_empty()).then(|| line.to_ascii_lowercase())
                })
                .collect();
            assert_eq!(
                headers.iter().any(|h| h == "x-api-key: key-semantic"),
                reply.semantic_header
            );
            let retry = reply
                .retry
                .map(|s| format!("Retry-After: {s}\r\n"))
                .unwrap_or_default();
            write!(
                stream,
                "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                reply.status,
                reply.body.len(),
                retry,
                reply.body
            )
            .unwrap();
        }
    });
    (client, server)
}
fn ready(status: SearchStatus) -> (Receipt, bool, Box<Page>) {
    match status {
        SearchStatus::Ready {
            receipt,
            cached,
            page,
        } => (receipt, cached, page),
        other => panic!("Expected a ready page, got {other:?}"),
    }
}

#[test]
fn loopback_all_seven_pagination_rate_limit_retry_cache_and_emg_review() {
    runtime().block_on(async {
        let (_dir, store) = store();
        let token = CancellationToken::new();
        let mut pins = Vec::new();
        let mut seed = None;
        for provider in Provider::ALL {
            let first = script(provider, false);
            let hashes: Vec<_> = first.iter().map(|r| sha(r.body.as_bytes())).collect();
            let mut throttle = script(provider, false).remove(0);
            throttle.status = 429;
            throttle.retry = Some(0);
            let mut replies = vec![throttle];
            replies.extend(first);
            if provider != Provider::Unpaywall {
                replies.extend(script(provider, true));
            }
            let (client, server) = serve(replies);
            let request = query(provider, None);
            let (receipt, cached, page) = ready(
                client
                    .search(&store, PROJECT, &request, &credentials(), &token)
                    .await
                    .unwrap(),
            );
            assert!(!cached);
            assert_eq!(
                page.responses
                    .iter()
                    .map(|r| r.sha256.clone())
                    .collect::<Vec<_>>(),
                hashes
            );
            let (_, bytes) = store
                .publication(PROJECT, &receipt.name, receipt.version)
                .unwrap();
            assert_eq!(sha(&bytes), receipt.sha256);
            for secret in [EMAIL, "key-openalex", "key-semantic", "key-ncbi"] {
                assert!(!std::str::from_utf8(&bytes).unwrap().contains(secret));
            }
            assert!(store
                .publication("other", &receipt.name, receipt.version)
                .is_err());
            let (again, hit, _) = ready(
                client
                    .search(&store, PROJECT, &request, &Credentials::default(), &token)
                    .await
                    .unwrap(),
            );
            assert!(hit);
            assert_eq!(receipt, again);
            let paper = PaperRef {
                page: receipt,
                index: 0,
            };
            assert_eq!(
                live::paper_details(&store, PROJECT, &paper).unwrap().title,
                TITLE
            );
            let cites = live::export_citation(&store, PROJECT, &paper).unwrap();
            assert!(cites.bibtex.contains(DOI));
            assert_eq!(cites.csl_json[0]["DOI"], DOI);
            assert!(live::paper_details(&store, "other", &paper).is_err());
            pins.push(live::add_to_project(&store, PROJECT, &paper).unwrap());
            if provider == Provider::EuropePmc {
                seed = Some(paper);
            }
            if provider == Provider::Unpaywall {
                assert!(page.next.is_none());
            } else {
                let cursor = page.next.expect("first page has continuation");
                let (_, cached, last) = ready(
                    client
                        .search(
                            &store,
                            PROJECT,
                            &query(provider, Some(cursor)),
                            &credentials(),
                            &token,
                        )
                        .await
                        .unwrap(),
                );
                assert!(!cached);
                assert!(last.next.is_none());
                assert_eq!(last.search.papers[0].doi.as_deref(), Some("10.5555/peer"));
            }
            server.join().unwrap();
        }
        let library = Library::load(&store, PROJECT, &pins).unwrap();
        let work = library.paper(&format!("doi:{DOI}")).unwrap();
        assert_eq!(work.origins.len(), 7);
        let graph = live::citation_graph(&store, PROJECT, &pins).unwrap();
        assert_eq!(graph["edges"][0]["cited"], "doi:10.5555/shared");
        let paper = seed.unwrap();
        let passage = review_passage(&store, &paper);
        let origin = work
            .origins
            .iter()
            .find(|o| o.provider == Provider::EuropePmc)
            .unwrap();
        let text = store
            .publish(
                PROJECT,
                "examined-quote.txt",
                "text/plain",
                None,
                passage.quote.as_bytes(),
            )
            .unwrap();
        let doc = Document::load(
            &store,
            &library,
            origin,
            &text,
            TextSource::OperatorSuppliedExcerpt,
        )
        .unwrap();
        let mut review = EvidenceGraph::new(&library);
        assert_eq!(
            review
                .assess(
                    &work.id,
                    "Held-out users had lower accuracy.",
                    &[SpanSelection {
                        document: &doc,
                        bytes: 0..doc.text().len(),
                        finding: Finding::Supports
                    }]
                )
                .unwrap(),
            ClaimStatus::Supported
        );
        assert_eq!(
            review
                .review("How does evaluation split affect EMG hand-gesture accuracy?")
                .rows
                .len(),
            1
        );
    });
}

fn review_passage(store: &DesktopStore, paper: &PaperRef) -> live::Passage {
    let pdf = store
        .publish(PROJECT, "fixture.pdf", "application/pdf", None, EMG_PDF)
        .unwrap();
    let text = "Évaluation EMG. Held-out users had lower accuracy.";
    let transcript = live::save_pdf_page(
        store,
        PROJECT,
        &PdfPage {
            paper: paper.clone(),
            pdf: pdf.clone(),
            page_number: 2,
            text: text.into(),
        },
    )
    .unwrap();
    let start = text.find("Held-out").unwrap();
    let passage = live::source_passage(store, PROJECT, &transcript, start, text.len()).unwrap();
    assert_eq!(passage.pdf, pdf);
    assert_eq!(passage.page_number, 2);
    assert_eq!(passage.quote, "Held-out users had lower accuracy.");
    assert_eq!(passage.quote_sha256, sha(passage.quote.as_bytes()));
    assert!(live::source_passage(store, PROJECT, &transcript, 1, 2).is_err());
    assert!(live::source_passage(store, "other", &transcript, start, text.len()).is_err());
    let mut forged = transcript.clone();
    forged.sha256 = "0".repeat(64);
    assert!(live::evidence_viewer(store, PROJECT, &forged).is_err());
    passage
}

#[test]
fn offline_credentials_cancellation_and_fixture_boundary() {
    runtime().block_on(async {
        let (_dir,store)=store();
        assert!(LiveClient::loopback("192.0.2.1:1234".parse().unwrap()).is_err());
        let client=LiveClient::new(&NetworkPolicy::default()).unwrap();
        let token=CancellationToken::new();
        for (provider,key) in [(Provider::OpenAlex,"OPENALEX_API_KEY"),(Provider::SemanticScholar,"SEMANTIC_SCHOLAR_API_KEY"),(Provider::Pubmed,"ATHENA_LITERATURE_EMAIL"),(Provider::Unpaywall,"ATHENA_LITERATURE_EMAIL")] {
            assert!(matches!(client.search(&store,PROJECT,&query(provider,None),&Credentials::default(),&token).await.unwrap(), SearchStatus::PendingCredentials{required,..} if required==key));
        }
        assert!(client.search(&store,PROJECT,&query(Provider::Unpaywall,Some("1".into())),&credentials(),&token).await.is_err());
        token.cancel();
        assert_eq!(client.search(&store,PROJECT,&query(Provider::Crossref,None),&credentials(),&token).await.unwrap_err().code,"cancelled");
        assert!(store.publications_page(PROJECT,None).unwrap().editions.is_empty());
    });
}

#[test]
#[ignore = "LIVE EXTERNAL NETWORK: needs all configured credentials and access to official HTTPS services"]
fn live_external_network_provider_smoke() {
    runtime().block_on(async {
        let (_dir, store) = store();
        let client = LiveClient::new(&NetworkPolicy::from_env().unwrap()).unwrap();
        for provider in Provider::ALL {
            let mut input = query(provider, None);
            input.query = if provider == Provider::Unpaywall {
                "10.1038/nature12373"
            } else {
                "surface electromyography hand gesture"
            }
            .into();
            let (_, cached, page) = ready(
                client
                    .search(
                        &store,
                        PROJECT,
                        &input,
                        &Credentials::from_env(),
                        &CancellationToken::new(),
                    )
                    .await
                    .unwrap(),
            );
            assert!(!cached && !page.search.papers.is_empty());
            assert!(page
                .responses
                .iter()
                .all(|r| r.endpoint.starts_with("https://")));
        }
    });
}

// Two pages of synthetic, embedded WinAnsi text with a real cross-reference table.
const EMG_PDF: &[u8] = br"%PDF-1.4
1 0 obj
<< /Type /Catalog /Pages 2 0 R >>
endobj
2 0 obj
<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>
endobj
3 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>
endobj
4 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>
endobj
5 0 obj
<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>
endobj
6 0 obj
<< /Length 65 >>
stream
BT /F1 12 Tf 50 720 Td (Synthetic EMG hand-gesture review) Tj ET
endstream
endobj
7 0 obj
<< /Length 85 >>
stream
BT /F1 12 Tf 50 720 Td (\311valuation EMG. Held-out users had lower accuracy.) Tj ET
endstream
endobj
xref
0 8
0000000000 65535 f 
0000000009 00000 n 
0000000058 00000 n 
0000000121 00000 n 
0000000247 00000 n 
0000000373 00000 n 
0000000470 00000 n 
0000000584 00000 n 
trailer
<< /Size 8 /Root 1 0 R >>
startxref
718
%%EOF
";
